//! Cached presentation only. Buttons delegate to the same captured commands.
use super::*;
use bevy_egui::{egui, EguiContexts};
#[derive(Resource, Default)]
pub struct Panel {
    open: bool,
    action: Option<(String, bool)>,
    message: Option<String>,
    refresh: bool,
}
pub fn open(world: &mut World, _: &Value) -> Result<CommandResult, String> {
    world.resource_mut::<Panel>().open = true;
    Ok(CommandResult::default())
}
pub fn process(world: &mut World) {
    let action = world.resource_mut::<Panel>().action.take();
    if let Some((id, enabled)) = action {
        let result = continuation::set_automatic(world, &id, enabled);
        world.resource_mut::<Panel>().message = Some(match result {
            Ok(_) => if enabled {
                "Compatible replacement authorized. User changes still require a new plan."
            } else {
                "Automatic replacement paused."
            }
            .into(),
            Err(e) => e,
        });
    }
    if std::mem::take(&mut world.resource_mut::<Panel>().refresh) {
        delivery::request_refresh(world);
        world.resource_mut::<Panel>().message =
            Some("Checking released components in the background…".into());
    }
}
pub fn draw(
    mut contexts: EguiContexts,
    mut panel: ResMut<Panel>,
    overview: Res<RefinementOverview>,
) {
    if !panel.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let mut open = true;
    egui::Window::new("Provisional components").id(egui::Id::new("provisional_components"))
        .open(&mut open).default_size(egui::vec2(640.,400.)).show(ctx,|ui|{
            ui.label(&overview.headline).on_hover_text(&overview.detail);
            ui.label("Keep designing while the curator researches and reviews missing components. A release only replaces unchanged, compatible interim components when authorized.");
            if ui.button("Check for released components").clicked(){panel.refresh=true;}
            if let Some(message)=&panel.message{ui.label(message);}
            let rows=overview.value["provisional_components"].as_array();
            if rows.is_none_or(|r|r.is_empty()){ui.label("No provisional components. Your agent can retain a lower-level Definition and request missing knowledge from the curator.");}
            if let Some(rows)=rows{egui::ScrollArea::vertical().show(ui,|ui|{for row in rows{
                ui.separator();
                ui.label(format!("{} · {} occurrences · {} → {}",row["element_class"].as_str().unwrap_or("Component"),row["occurrence_ids"].as_array().map_or(0,Vec::len),row["actual_component_state"].as_str().unwrap_or("Undeclared"),row["requested_state"].as_str().unwrap_or("Not set")));
                if row["state"]=="replaced"{ui.label("Curated component applied. Model refinement still requires validation.");continue;}
                ui.label(if row["curator_submitted"]==true{"Curator notified. Research or independent review may still be in progress."}else{"Gap recorded locally. Delivery to the curator is not yet confirmed."});
                if let Some(notice)=row["notice"].as_str(){ui.label(notice);}
                let enabled=row["auto_replace"]==true;
                if ui.button(if enabled{"Pause replacement"}else{"Allow compatible replacement"}).clicked(){
                    if let Some(id)=row["id"].as_str(){panel.action=Some((id.into(),!enabled));}
                }
            }});}
        });
    panel.open = open;
}
