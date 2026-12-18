//! Floor Plan stencil: the Definitions that carry a plan symbol, ready to
//! place on the shown plan level.
//!
//! The stencil is a view over the ordinary Definition sources (the document
//! and every loaded library); it owns no content. A 3D Definition paired with
//! a 2D symbol is listed once, as the 3D object; a symbol that something else
//! pairs with is its 2D half and is not listed separately. Placement runs the
//! ordinary `modeling.instantiate_definition` command at the shown level's
//! floor, so the panel's drag-and-drop and agents share one path.

use std::collections::HashSet;

use bevy::prelude::*;
use serde_json::{json, Value};

use crate::plugins::{
    command_registry::CommandResult,
    drafting::plan_cut::PlanCutState,
    modeling::{
        definition::{
            Definition, DefinitionId, DefinitionLibraryRegistry, DefinitionLookup,
            DefinitionVisibility,
        },
        definition_assets::DefinitionWorldExt,
        plan_symbol::{resolve_plan_symbol_with, PlanSegments, PlanVariable, PlanVariables},
    },
    registry_generation::RegistryGeneration,
};

/// One placeable stencil item.
#[derive(Debug, Clone)]
pub struct StencilEntry {
    /// The Definition placed (the 3D object, or a 2D-only symbol).
    pub definition_id: DefinitionId,
    /// `None` for the document's own Definitions.
    pub library_id: Option<String>,
    pub library_name: Option<String>,
    pub name: String,
    pub category: String,
    pub symbol_id: DefinitionId,
    /// No 3D body: the item exists only in plan.
    pub two_d_only: bool,
    /// The symbol sizes itself to each occurrence.
    pub parametric: bool,
    /// The symbol drawn at its nominal size, for previews.
    pub preview: PlanSegments,
}

impl StencilEntry {
    fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || [&self.name, &self.category, &self.definition_id.0]
                .iter()
                .any(|text| text.to_lowercase().contains(&query))
    }

    fn to_json(&self) -> Value {
        json!({
            "definition_id": self.definition_id.0,
            "library_id": self.library_id,
            "library_name": self.library_name,
            "name": self.name,
            "category": self.category,
            "symbol_id": self.symbol_id.0,
            "pairing": if self.two_d_only { "2d_only" } else { "3d_with_plan_symbol" },
            "symbol_sizing": if self.parametric { "fits_each_occurrence" } else { "fixed" },
        })
    }
}

const UNCATEGORIZED: &str = "Other";
const NOMINAL_SIZE_M: f32 = 1.0;

/// Stencil items of one Definition source, sorted by category then name.
fn source_entries<'a>(
    definitions: impl IntoIterator<Item = &'a Definition> + Clone,
    get: impl Fn(&DefinitionId) -> Option<&'a Definition> + Copy,
    library: Option<(&str, &str)>,
    out: &mut Vec<StencilEntry>,
) {
    // A symbol a 3D object names is that object's 2D half.
    let referenced: HashSet<&DefinitionId> = definitions
        .clone()
        .into_iter()
        .filter_map(|definition| {
            let plan = definition.body.plan.as_ref()?;
            (!plan.has_linework())
                .then_some(plan.paired_definition.as_ref())
                .flatten()
        })
        .collect();
    for definition in definitions {
        if matches!(definition.visibility, DefinitionVisibility::InternalPart)
            || referenced.contains(&definition.id)
        {
            continue;
        }
        let Some(symbol) = resolve_plan_symbol_with(get, definition) else {
            continue;
        };
        let Some(plan) = symbol.body.plan.as_ref() else {
            continue;
        };
        let category = definition
            .body
            .plan
            .as_ref()
            .and_then(|plan| plan.category.clone())
            .or_else(|| plan.category.clone())
            .unwrap_or_else(|| UNCATEGORIZED.to_string());
        out.push(StencilEntry {
            definition_id: definition.id.clone(),
            library_id: library.map(|(id, _)| id.to_string()),
            library_name: library.map(|(_, name)| name.to_string()),
            name: definition.name.clone(),
            category,
            symbol_id: symbol.id.clone(),
            two_d_only: symbol.id == definition.id,
            parametric: !plan.is_static(),
            preview: plan
                .evaluate(&nominal_variables(definition, symbol))
                .unwrap_or_default(),
        });
    }
}

/// Variables for a preview: a nominal footprint sized from the item's own
/// `width`/`depth`/`height` parameters when it has them, then its defaults.
fn nominal_variables(definition: &Definition, symbol: &Definition) -> PlanVariables {
    let defaults = |definition: &Definition| {
        definition
            .interface
            .parameters
            .0
            .iter()
            .filter_map(|param| {
                Some((
                    param.name.clone(),
                    PlanVariable::from_json(&param.default_value)?,
                ))
            })
            .collect::<Vec<_>>()
    };
    let mut values = defaults(symbol);
    values.extend(defaults(definition));
    let size = |name: &str| {
        values
            .iter()
            .rev()
            .find_map(|(key, value)| match value {
                PlanVariable::Number(number) if key == name && *number > 0.0 => {
                    Some(*number as f32)
                }
                _ => None,
            })
            .unwrap_or(NOMINAL_SIZE_M)
    };
    let half = Vec3::new(size("width"), size("height"), size("depth")) / 2.0;
    let mut variables = PlanVariables::footprint(
        Vec3::new(-half.x, 0.0, -half.z),
        Vec3::new(half.x, 2.0 * half.y, half.z),
    );
    variables.extend(values);
    PlanVariables::new(variables)
}

/// Placing a library item adopts it into the project, which would list it a
/// second time. List the project's copy once, under its library's name, and
/// drop the library entry it came from, so the stencil does not grow (and
/// shift under the pointer) with every placement.
fn collapse_adopted_copies(world: &World, entries: &mut Vec<StencilEntry>) {
    let mut adopted = HashSet::new();
    for entry in entries
        .iter_mut()
        .filter(|entry| entry.library_id.is_none())
    {
        let Some(origin) = crate::plugins::definition_adoption::origin(world, &entry.definition_id)
        else {
            continue;
        };
        entry.library_name = world
            .get_resource::<DefinitionLibraryRegistry>()
            .and_then(|libraries| {
                libraries.get(&crate::plugins::modeling::definition::DefinitionLibraryId(
                    origin.library_id.clone(),
                ))
            })
            .map(|library| library.name.clone());
        adopted.insert((origin.library_id, origin.source_definition_id));
    }
    entries.retain(|entry| {
        entry.library_id.as_ref().is_none_or(|library_id| {
            !adopted.contains(&(library_id.clone(), entry.definition_id.0.clone()))
        })
    });
}

/// Every placeable stencil item: the document's, then each library's.
pub fn stencil_entries(world: &World) -> Vec<StencilEntry> {
    let mut entries = Vec::new();
    if let Some(definitions) = world.try_definitions() {
        let list = definitions.list();
        source_entries(
            list.iter().copied(),
            |id| definitions.get(id),
            None,
            &mut entries,
        );
    }
    if let Some(libraries) = world.get_resource::<DefinitionLibraryRegistry>() {
        let mut libraries = libraries.list();
        libraries.sort_by(|a, b| a.name.cmp(&b.name));
        for library in libraries {
            source_entries(
                library.definitions.values(),
                |id| library.definitions.get(id),
                Some((library.id.0.as_str(), library.name.as_str())),
                &mut entries,
            );
        }
    }
    collapse_adopted_copies(world, &mut entries);
    entries.sort_by(|a, b| {
        (a.category == UNCATEGORIZED, &a.category, &a.name).cmp(&(
            b.category == UNCATEGORIZED,
            &b.category,
            &b.name,
        ))
    });
    entries
}

/// Stencil items cached for the panel, rebuilt only when a Definition
/// source changes.
#[derive(Resource, Default)]
pub struct StencilCache {
    key: Option<(RegistryGeneration, RegistryGeneration)>,
    entries: Vec<StencilEntry>,
}

impl StencilCache {
    pub fn entries(&self) -> &[StencilEntry] {
        &self.entries
    }
}

/// Keep the panel's stencil current (cheap when nothing changed).
pub fn refresh_stencil_cache(world: &mut World) {
    let key = (
        world
            .try_definitions()
            .map(|definitions| definitions.generation())
            .unwrap_or_default(),
        world
            .get_resource::<DefinitionLibraryRegistry>()
            .map(DefinitionLibraryRegistry::generation)
            .unwrap_or_default(),
    );
    if world
        .get_resource::<StencilCache>()
        .is_some_and(|cache| cache.key == Some(key))
    {
        return;
    }
    let entries = stencil_entries(world);
    world.insert_resource(StencilCache {
        key: Some(key),
        entries,
    });
}

/// `drafting.list_stencil`: the placeable plan-symbol items.
pub(crate) fn execute_list_stencil(
    world: &mut World,
    params: &Value,
) -> Result<CommandResult, String> {
    let query = params.get("query").and_then(Value::as_str).unwrap_or("");
    let category = params.get("category").and_then(Value::as_str);
    let entries: Vec<Value> = stencil_entries(world)
        .iter()
        .filter(|entry| entry.matches(query))
        .filter(|entry| {
            category.is_none_or(|category| entry.category.eq_ignore_ascii_case(category))
        })
        .map(StencilEntry::to_json)
        .collect();
    let mut categories: Vec<String> = stencil_entries(world)
        .into_iter()
        .map(|entry| entry.category)
        .collect();
    categories.dedup();
    Ok(CommandResult {
        output: Some(json!({
            "items": entries,
            "categories": categories,
            "place_with": "drafting.place_stencil_item",
        })),
        ..CommandResult::default()
    })
}

/// The world point an item placed at plan position `(x, z)` stands on: the
/// shown level's floor, or the ground outside Floor Plan mode.
pub fn stencil_placement_point(world: &World, x: f32, z: f32) -> Vec3 {
    let floor = world
        .get_resource::<PlanCutState>()
        .and_then(PlanCutState::view_range)
        .and_then(|range| range.level)
        .map_or(0.0, |level| level.floor_elevation_m);
    Vec3::new(x, floor, z)
}

/// `drafting.place_stencil_item`: place an item on the shown plan level.
pub(crate) fn execute_place_stencil_item(
    world: &mut World,
    params: &Value,
) -> Result<CommandResult, String> {
    let definition_id = params
        .get("definition_id")
        .and_then(Value::as_str)
        .ok_or("definition_id is required")?;
    let [x, z] = params
        .get("at")
        .and_then(|value| serde_json::from_value::<[f32; 2]>(value.clone()).ok())
        .filter(|[x, z]| x.is_finite() && z.is_finite())
        .ok_or("at must be the plan position [x, z] in metres")?;
    let yaw_deg = params.get("yaw_deg").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let point = stencil_placement_point(world, x, z);
    // `at` is a world plan position; creation composes the current authoring
    // frame (an entered group or the active Draft's plane), so hand it the
    // placement expressed in that frame.
    let frame = crate::plugins::commands::current_authoring_frame(world);
    let to_local = frame.rotation.inverse();
    let offset = to_local * (point - frame.translation);
    let rotation = to_local * Quat::from_rotation_y(yaw_deg.to_radians());
    let mut instantiate = json!({
        "definition_id": definition_id,
        "host_mode": "unhosted",
        "offset": [offset.x, offset.y, offset.z],
        "rest_on_offset": true,
        "rotation": [rotation.x, rotation.y, rotation.z, rotation.w],
    });
    // Sizes and choices (`overrides`) and a `label` pass straight through.
    for key in ["library_id", "overrides", "label"] {
        if let Some(value) = params.get(key).filter(|value| !value.is_null()) {
            instantiate[key] = value.clone();
        }
    }
    let result =
        crate::plugins::definition_browser::execute_instantiate_definition(world, &instantiate)?;
    // A drop from the panel selects what it placed, ready to move or turn.
    if params.get("select").and_then(Value::as_bool) == Some(true) {
        let placed = result
            .output
            .as_ref()
            .and_then(|output| output["element_id"].as_u64())
            .and_then(|id| {
                crate::plugins::commands::find_entity_by_element_id(
                    world,
                    crate::plugins::identity::ElementId(id),
                )
            });
        crate::plugins::selection::replace_selection(world, placed);
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Stencil panel state (session only).
#[derive(Resource)]
pub struct StencilPanelState {
    pub open: bool,
    pub search: String,
    /// The item being dragged out of the panel.
    dragging: Option<usize>,
    /// A drop waiting for the viewport camera: item and window position.
    pending_drop: Option<(usize, Vec2)>,
}

impl Default for StencilPanelState {
    fn default() -> Self {
        Self {
            open: true,
            search: String::new(),
            dragging: None,
            pending_drop: None,
        }
    }
}

/// Run condition: the stencil is shown (Floor Plan mode, plan view, open).
pub fn stencil_panel_shown(
    workspace: Option<Res<super::workspace::DraftingWorkspaceState>>,
    plan: Option<Res<PlanCutState>>,
    panel: Option<Res<StencilPanelState>>,
) -> bool {
    workspace.is_some_and(|workspace| workspace.is_active())
        && plan.is_some_and(|plan| plan.view_range().is_some())
        && panel.is_some_and(|panel| panel.open)
}

const TILE_PX: f32 = 40.0;
/// Previews are small, so their strokes are thinner than the live view's.
const PREVIEW_STROKE_SCALE: f32 = 0.6;
const PANEL_WIDTH_PX: f32 = 230.0;

/// Draw an item's symbol into `rect`, fitted and centred; plan +Z points
/// down the screen as in the top-down view.
fn paint_preview(
    painter: &bevy_egui::egui::Painter,
    rect: bevy_egui::egui::Rect,
    entry: &StencilEntry,
) {
    use bevy_egui::egui;
    let points = entry
        .preview
        .iter()
        .flat_map(|(_, lines)| lines.iter().flat_map(|(a, b)| [*a, *b]));
    let (min, max) = points.fold(
        (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
        |(min, max), point| (min.min(point.xz()), max.max(point.xz())),
    );
    if !min.cmple(max).all() {
        return;
    }
    let size = (max - min).max_element().max(1e-3);
    let scale = (rect.width() - 6.0) / size;
    let centre = (min + max) / 2.0;
    let to_screen = |point: Vec3| {
        let local = (point.xz() - centre) * scale;
        rect.center() + egui::vec2(local.x, local.y)
    };
    let color = painter.ctx().global_style().visuals.text_color();
    for (weight, lines) in &entry.preview {
        let width = weight.screen_width_px() * PREVIEW_STROKE_SCALE;
        for (a, b) in lines {
            painter.line_segment(
                [to_screen(*a), to_screen(*b)],
                egui::Stroke::new(width, color),
            );
        }
    }
}

/// Floor Plan stencil panel: items grouped by category; drag one onto the
/// plan to place it on the shown level. It opens at the top left of
/// `available`, under the level picker, clear of the Properties sheet.
pub fn draw_stencil_panel(
    ctx: &bevy_egui::egui::Context,
    available: bevy_egui::egui::Rect,
    cache: &StencilCache,
    state: &mut StencilPanelState,
    window_cursor: Option<Vec2>,
    pending: &mut crate::plugins::command_registry::PendingCommandInvocations,
) {
    use bevy_egui::egui;
    let entries = cache.entries();
    egui::Area::new(egui::Id::new("floor_plan_stencil"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_TOP)
        .fixed_pos(available.left_top() + egui::vec2(10.0, 10.0))
        .show(ctx, |ui| {
            crate::plugins::egui_chrome::overlay_frame().show(ui, |ui| {
                    ui.set_width(PANEL_WIDTH_PX);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Stencil").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✕").on_hover_text("Hide the stencil").clicked() {
                                state.open = false;
                            }
                        });
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut state.search)
                            .hint_text("Search furniture, fixtures")
                            .desired_width(f32::INFINITY),
                    );
                    if entries.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                "No items with plan symbols yet. Give a Definition a plan symbol, or load a symbol library.",
                            )
                            .small()
                            .weak(),
                        );
                        return;
                    }
                    let max_height = (available.height() - 120.0).clamp(160.0, 520.0);
                    egui::ScrollArea::vertical()
                        .max_height(max_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let mut category: Option<&str> = None;
                            for (index, entry) in entries.iter().enumerate() {
                                if !entry.matches(&state.search) {
                                    continue;
                                }
                                if category != Some(entry.category.as_str()) {
                                    category = Some(entry.category.as_str());
                                    ui.add_space(4.0);
                                    ui.label(egui::RichText::new(&entry.category).small().weak());
                                }
                                draw_tile(ui, index, entry, state, pending);
                            }
                        });
                    ui.label(
                        egui::RichText::new("Drag onto the plan to place")
                            .small()
                            .weak(),
                    );
                });
        });

    // The dragged item follows the pointer; releasing it over the plan
    // places it (over the panel or other chrome cancels).
    let Some(index) = state.dragging else {
        return;
    };
    let Some(entry) = entries.get(index) else {
        state.dragging = None;
        return;
    };
    if let Some(pointer) = ctx.pointer_latest_pos() {
        egui::Area::new(egui::Id::new("floor_plan_stencil_drag"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(pointer + egui::vec2(12.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(TILE_PX, TILE_PX), egui::Sense::hover());
                    paint_preview(ui.painter(), rect, entry);
                    ui.label(&entry.name);
                });
            });
    }
    if ctx.input(|input| input.pointer.any_released()) {
        state.dragging = None;
        let over_chrome = ctx.pointer_latest_pos().is_some_and(|pointer| {
            ctx.layer_id_at(pointer)
                .is_some_and(|layer| layer.order != egui::Order::Background)
        });
        if !over_chrome {
            if let Some(cursor) = window_cursor {
                state.pending_drop = Some((index, cursor));
            }
        }
    }
}

fn draw_tile(
    ui: &mut bevy_egui::egui::Ui,
    index: usize,
    entry: &StencilEntry,
    state: &mut StencilPanelState,
    pending: &mut crate::plugins::command_registry::PendingCommandInvocations,
) {
    use bevy_egui::egui;
    let response = ui
        .horizontal(|ui| {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(TILE_PX, TILE_PX), egui::Sense::hover());
            ui.painter().rect_stroke(
                rect,
                2.0,
                ui.visuals().widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
            paint_preview(ui.painter(), rect, entry);
            ui.vertical(|ui| {
                ui.add(egui::Label::new(&entry.name).truncate());
                let mut detail = if entry.two_d_only {
                    "Plan only"
                } else {
                    "Plan and 3D"
                }
                .to_string();
                if let Some(library) = &entry.library_name {
                    detail = format!("{detail} · {library}");
                }
                ui.add(egui::Label::new(egui::RichText::new(detail).small().weak()).truncate());
            });
        })
        .response;
    let response = ui
        .interact(
            response.rect,
            ui.id().with(("stencil_tile", index)),
            egui::Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::Grab);
    if response.drag_started_by(egui::PointerButton::Primary) {
        state.dragging = Some(index);
    }
    // Same Definition menu as the Definitions browser: Properties… opens the
    // Definition Editor.
    response.context_menu(|ui| {
        crate::plugins::definition_browser::draw_definition_action_menu(
            ui,
            pending,
            entry.definition_id.as_str(),
            entry.library_id.as_deref(),
        );
    });
}

/// Turn a drop on the viewport into `drafting.place_stencil_item` at the
/// plan point under the pointer, on the shown level's floor.
pub fn resolve_stencil_drop(world: &mut World) {
    let Some((index, cursor)) = world
        .get_resource_mut::<StencilPanelState>()
        .and_then(|mut state| state.pending_drop.take())
    else {
        return;
    };
    let Some(entry) = world
        .get_resource::<StencilCache>()
        .and_then(|cache| cache.entries().get(index).cloned())
    else {
        return;
    };
    let floor = stencil_placement_point(world, 0.0, 0.0).y;
    let mut cameras = world.query::<(
        &Camera,
        &GlobalTransform,
        Option<&crate::plugins::camera::OrbitCamera>,
    )>();
    let ray = crate::plugins::cursor::active_orbit_camera(cameras.iter(world))
        .or_else(|| cameras.iter(world).next())
        .and_then(|(camera, transform, _)| camera.viewport_to_world(transform, cursor).ok());
    let Some(ray) = ray else {
        return;
    };
    if let Some(params) = drop_parameters(&entry, ray, floor) {
        crate::plugins::command_registry::queue_command_invocation_resource(
            &mut world
                .resource_mut::<crate::plugins::command_registry::PendingCommandInvocations>(),
            "drafting.place_stencil_item",
            params,
        );
    }
}

/// The `drafting.place_stencil_item` parameters for dropping `entry` where
/// the view ray meets the floor.
fn drop_parameters(entry: &StencilEntry, ray: Ray3d, floor: f32) -> Option<Value> {
    let point = plan_point(ray, floor)?;
    let mut params = json!({
        "definition_id": entry.definition_id.0,
        "at": [point.x, point.z],
        "select": true,
    });
    if let Some(library_id) = &entry.library_id {
        params["library_id"] = json!(library_id);
    }
    Some(params)
}

/// Where a view ray meets the floor plane at `floor` (world Y).
fn plan_point(ray: Ray3d, floor: f32) -> Option<Vec3> {
    let direction = *ray.direction;
    if direction.y.abs() < 1e-6 {
        return None;
    }
    let t = (floor - ray.origin.y) / direction.y;
    Some(ray.origin + direction * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::drafting::{
        plan_symbols::tests::{definition, levels, world},
        PlanLevelProvider,
    };
    use crate::plugins::modeling::{
        definition::{
            DefinitionKind, DefinitionLibrary, DefinitionLibraryId, DefinitionLibraryScope,
        },
        plan_symbol::PlanRepresentation,
    };

    fn plan(value: Value) -> Option<PlanRepresentation> {
        Some(serde_json::from_value(value).unwrap())
    }

    fn square(category: Option<&str>) -> Value {
        json!({
            "category": category,
            "linework": [{"type": "polyline", "closed": true,
                "points": [["min_x", "min_z"], ["max_x", "min_z"], ["max_x", "max_z"], ["min_x", "max_z"]]}]
        })
    }

    #[test]
    fn lists_pairs_once_and_2d_only_items_by_category() {
        let mut world = world();
        let mut table = definition(
            "table",
            DefinitionKind::Solid,
            plan(json!({"paired_definition": "table_symbol", "category": "Furniture"})),
        );
        table.name = "Dining table".into();
        world.insert_definition(table);
        let mut symbol = square(None);
        symbol["paired_definition"] = json!("table");
        world.insert_definition(definition(
            "table_symbol",
            DefinitionKind::Annotation,
            plan(symbol),
        ));
        world.insert_definition(definition(
            "rug",
            DefinitionKind::Annotation,
            plan(json!({"linework": [{"type": "circle", "center": [0, 0], "radius": 1}]})),
        ));
        world.insert_definition(definition("plain_box", DefinitionKind::Solid, None));
        let mut hidden = definition("part", DefinitionKind::Solid, plan(square(None)));
        hidden.visibility = DefinitionVisibility::InternalPart;
        world.insert_definition(hidden);

        let mut library = DefinitionLibrary {
            id: DefinitionLibraryId("kitchen".into()),
            name: "Kitchen symbols".into(),
            scope: DefinitionLibraryScope::DocumentLocal,
            source_path: None,
            tags: Vec::new(),
            definitions: Default::default(),
            draft_status: Default::default(),
        };
        library.insert(definition(
            "sink",
            DefinitionKind::Annotation,
            plan(square(Some("Kitchen"))),
        ));
        let mut libraries = DefinitionLibraryRegistry::default();
        libraries.insert(library);
        world.insert_resource(libraries);

        let entries = stencil_entries(&world);
        let summary: Vec<(&str, &str, bool, bool)> = entries
            .iter()
            .map(|entry| {
                (
                    entry.definition_id.0.as_str(),
                    entry.category.as_str(),
                    entry.two_d_only,
                    entry.parametric,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("table", "Furniture", false, true),
                ("sink", "Kitchen", true, true),
                ("rug", "Other", true, false),
                // The shared fixture's washer, paired with a fixed symbol.
                ("washer", "Other", false, false),
            ]
        );
        assert_eq!(entries[0].symbol_id.0, "table_symbol");
        assert_eq!(entries[1].library_id.as_deref(), Some("kitchen"));
        // The nominal preview is a 1 m square.
        let lines = &entries[0].preview[0].1;
        assert_eq!(lines.len(), 4);
        assert!(lines
            .iter()
            .all(|(a, b)| (a.distance(*b) - 1.0).abs() < 1e-5));
        assert!(entries[0].matches("dining"));
        assert!(!entries[0].matches("sink"));

        // Placing the library sink adopts a project copy. The stencil then
        // lists that copy once, under the library's name, not the item twice.
        let mut copy = definition(
            "sink_copy",
            DefinitionKind::Annotation,
            plan(square(Some("Kitchen"))),
        );
        copy.name = "sink".into();
        world.insert_definition(copy);
        world.insert_resource(crate::plugins::persistence::ProjectExtensions(
            json!({"core.component_adoptions.v1": {"sink_copy": {
                "library_id": "kitchen", "source_definition_id": "sink"}}})
            .as_object()
            .unwrap()
            .clone(),
        ));
        let sinks: Vec<_> = stencil_entries(&world)
            .into_iter()
            .filter(|entry| entry.category == "Kitchen")
            .map(|entry| (entry.definition_id.0, entry.library_id, entry.library_name))
            .collect();
        assert_eq!(
            sinks,
            vec![("sink_copy".into(), None, Some("Kitchen symbols".into()))]
        );
    }

    /// Run one egui frame of the panel with the pointer at `pointer`,
    /// pressed or released.
    fn panel_frame(
        ctx: &bevy_egui::egui::Context,
        cache: &StencilCache,
        state: &mut StencilPanelState,
        pointer: bevy_egui::egui::Pos2,
        pressed: Option<bool>,
    ) {
        let button = pressed.map(|pressed| (bevy_egui::egui::PointerButton::Primary, pressed));
        panel_frame_with(ctx, cache, state, pointer, button);
    }

    /// One egui frame of the panel with any pointer button edge; returns the
    /// commands the panel queued.
    fn panel_frame_with(
        ctx: &bevy_egui::egui::Context,
        cache: &StencilCache,
        state: &mut StencilPanelState,
        pointer: bevy_egui::egui::Pos2,
        button: Option<(bevy_egui::egui::PointerButton, bool)>,
    ) -> crate::plugins::command_registry::PendingCommandInvocations {
        use bevy_egui::egui;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let mut events = vec![egui::Event::PointerMoved(pointer)];
        if let Some((button, pressed)) = button {
            events.push(egui::Event::PointerButton {
                pos: pointer,
                button,
                pressed,
                modifiers: Default::default(),
            });
        }
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut pending = crate::plugins::command_registry::PendingCommandInvocations::default();
        let mut output = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            draw_stencil_panel(
                &ctx,
                screen,
                cache,
                state,
                Some(Vec2::new(pointer.x, pointer.y)),
                &mut pending,
            );
        });
        output.textures_delta.clear();
        pending
    }

    #[test]
    fn right_clicking_a_tile_opens_the_definition_menu_without_dragging() {
        use bevy_egui::egui;
        let mut world = world();
        refresh_stencil_cache(&mut world);
        let cache = world.remove_resource::<StencilCache>().unwrap();
        let ctx = egui::Context::default();
        let mut state = StencilPanelState::default();
        panel_frame(&ctx, &cache, &mut state, egui::pos2(600.0, 400.0), None);
        let tile_x = 10.0 + 20.0;
        let secondary = egui::PointerButton::Secondary;
        let opened = (40..160).step_by(4).any(|y| {
            let at = egui::pos2(tile_x, y as f32);
            panel_frame_with(&ctx, &cache, &mut state, at, Some((secondary, true)));
            panel_frame_with(&ctx, &cache, &mut state, at, Some((secondary, false)));
            panel_frame(&ctx, &cache, &mut state, at, None);
            ctx.any_popup_open()
        });
        assert!(opened, "a secondary click on a tile opens its context menu");
        assert_eq!(
            state.dragging, None,
            "a right-click never starts a placement drag"
        );
    }

    #[test]
    fn dragging_a_tile_onto_the_plan_queues_a_drop_and_the_panel_cancels() {
        use bevy_egui::egui;
        let mut world = world();
        refresh_stencil_cache(&mut world);
        let cache = world.remove_resource::<StencilCache>().unwrap();
        assert_eq!(cache.entries().len(), 1);
        let ctx = egui::Context::default();
        let mut state = StencilPanelState::default();
        // Lay the panel out once, then press on the first tile and drag away.
        panel_frame(&ctx, &cache, &mut state, egui::pos2(600.0, 400.0), None);
        let tile = egui::pos2(10.0 + 20.0, 90.0);
        let mut pressed_on_tile = false;
        for y in (40..160).step_by(4) {
            let at = egui::pos2(tile.x, y as f32);
            panel_frame(&ctx, &cache, &mut state, at, Some(true));
            panel_frame(
                &ctx,
                &cache,
                &mut state,
                egui::pos2(at.x - 30.0, at.y + 30.0),
                None,
            );
            panel_frame(&ctx, &cache, &mut state, egui::pos2(400.0, 500.0), None);
            if state.dragging.is_some() {
                pressed_on_tile = true;
                break;
            }
            panel_frame(
                &ctx,
                &cache,
                &mut state,
                egui::pos2(400.0, 500.0),
                Some(false),
            );
            state.pending_drop = None;
        }
        assert!(pressed_on_tile, "a press on a tile starts a drag");
        // Released over the plan: one drop at the pointer.
        panel_frame(
            &ctx,
            &cache,
            &mut state,
            egui::pos2(400.0, 500.0),
            Some(false),
        );
        assert_eq!(state.dragging, None);
        assert_eq!(state.pending_drop, Some((0, Vec2::new(400.0, 500.0))));

        // Released back over the panel: cancelled.
        state.pending_drop = None;
        state.dragging = Some(0);
        panel_frame(&ctx, &cache, &mut state, tile, Some(false));
        assert_eq!(state.dragging, None);
        assert_eq!(state.pending_drop, None);
    }

    #[test]
    fn items_stand_on_the_shown_level_floor() {
        let mut world = world();
        assert_eq!(
            stencil_placement_point(&world, 1.0, 2.0),
            Vec3::new(1.0, 0.0, 2.0)
        );
        world.insert_resource(PlanLevelProvider(levels));
        world
            .resource_mut::<crate::plugins::drafting::DraftingWorkspaceState>()
            .activate_for_test();
        crate::plugins::drafting::plan_cut::sync_plan_cut_plane(&mut world);
        let point = stencil_placement_point(&world, 1.0, 2.0);
        assert_eq!(point, Vec3::new(1.0, 0.5, 2.0));

        // A top-down drop meets that floor straight below the pointer.
        let ray = Ray3d::new(Vec3::new(1.0, 40.0, 2.0), Dir3::NEG_Y);
        assert_eq!(plan_point(ray, 0.5), Some(point));
        let flat = Ray3d::new(Vec3::ZERO, Dir3::X);
        assert_eq!(plan_point(flat, 0.5), None);

        // The drop asks for exactly the command agents use.
        let entry = stencil_entries(&world).remove(0);
        let params = drop_parameters(&entry, ray, 0.5).unwrap();
        assert_eq!(
            params,
            json!({"definition_id": "washer", "at": [1.0, 2.0], "select": true})
        );
    }
}
