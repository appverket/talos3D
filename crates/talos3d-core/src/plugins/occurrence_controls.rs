//! Property-inspector presentation for the registered occurrence edit request.
//! The UI captures intent only; the same planner used by MCP owns validation,
//! dependent snapshots, freshness and command history.
use crate::plugins::{
    authored_edit_plan::{
        queue_captured_plan,
        requests::{self, EditRequestRegistry},
    },
    design_explanation::DesignExplanation,
    history::{History, ModelRevision},
    property_edit::PropertyPanelData,
};
use bevy::prelude::*;
use bevy_egui::egui;
use serde_json::{json, Value};

#[derive(Clone, Default)]
pub struct OccurrenceControlEditor {
    pub available: bool,
    pub session: Option<ControlSession>,
    /// Set by the inspector when an inline edit should commit this frame.
    pub(crate) commit_requested: bool,
    /// Why the last inline edit was refused, shown under the grid. A
    /// successful edit shows itself in the field and the status bar, so it
    /// leaves nothing here to go stale after undo.
    pub feedback: String,
    /// The occurrence `feedback` is about.
    feedback_element: Option<u64>,
}

#[derive(Clone)]
pub struct ControlSession {
    pub element_id: u64,
    pub parameter: String,
    pub buffer: String,
    pub original_value: serde_json::Value,
    pub base_revision: ModelRevision,
}

/// The editable Definition parameters of the selected occurrence (a door's
/// width, height, type, swing, …), drawn as an always-open "Parameters"
/// section of the property inspector. Values come from the design
/// explanation's `definition_parameter` rows, which resolve through the
/// Definition registry; edits go through the `core.occurrence_parameters`
/// edit request, the same plan MCP `update_occurrence_overrides` uses, so
/// hosting, opening and dependent geometry stay consistent.
pub fn draw(
    ui: &mut egui::Ui,
    explanation: &DesignExplanation,
    editor: &mut OccurrenceControlEditor,
) {
    if !editor.available {
        return;
    }
    let Some(revision) = &explanation.model_revision else {
        return;
    };
    let rows: Vec<_> = explanation
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter(|r| r.details["authority"] == "definition_parameter")
        .collect();
    if rows.is_empty() {
        return;
    }
    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
    egui::CollapsingHeader::new("Parameters")
        .id_salt("occurrence_parameters")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("occurrence_parameter_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    for row in rows {
                        let Some(parameter) = row.details["parameter"].as_str() else {
                            continue;
                        };
                        let value = &row.details["value"];
                        ui.label(&row.label)
                            .on_hover_text(row.details["value_source"].as_str().unwrap_or(""));
                        if row.details["editable"] != true {
                            ui.weak(format!("{}  (read only)", row.text));
                            ui.end_row();
                            continue;
                        }
                        let begin = |buffer: String| ControlSession {
                            element_id: explanation.element_id,
                            parameter: parameter.into(),
                            buffer,
                            original_value: value.clone(),
                            base_revision: revision.clone(),
                        };
                        match &row.details["param_type"] {
                            Value::Object(kind) if kind.contains_key("Enum") => {
                                let options: Vec<String> = kind["Enum"]
                                    .as_array()
                                    .map(|v| {
                                        v.iter()
                                            .filter_map(|o| o.as_str().map(str::to_string))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let current = value.as_str().unwrap_or_default().to_string();
                                let mut chosen = current.clone();
                                egui::ComboBox::from_id_salt(("occurrence_param", parameter))
                                    .selected_text(&current)
                                    .show_ui(ui, |ui| {
                                        for option in &options {
                                            ui.selectable_value(
                                                &mut chosen,
                                                option.clone(),
                                                option,
                                            );
                                        }
                                    });
                                if chosen != current {
                                    editor.session = Some(begin(chosen));
                                    editor.commit_requested = true;
                                }
                            }
                            _ if value.is_boolean() => {
                                let mut checked = value.as_bool().unwrap_or_default();
                                if ui.checkbox(&mut checked, "").changed() {
                                    editor.session = Some(begin(checked.to_string()));
                                    editor.commit_requested = true;
                                }
                            }
                            _ => {
                                let shown =
                                    value.as_str().map(str::to_string).unwrap_or_else(|| {
                                        crate::plugins::design_explanation::display_value(value)
                                    });
                                ui.horizontal(|ui| {
                                    let editing = editor
                                        .session
                                        .as_mut()
                                        .filter(|s| s.parameter == parameter);
                                    let mut scratch = shown.clone();
                                    let in_session = editing.is_some();
                                    let buffer = match editing {
                                        Some(session) => &mut session.buffer,
                                        None => &mut scratch,
                                    };
                                    let response = ui.add(
                                        egui::TextEdit::singleline(buffer)
                                            .id(parameter_field_id(parameter))
                                            .desired_width(110.0),
                                    );
                                    if !in_session
                                        && (response.gained_focus() || response.changed())
                                    {
                                        editor.session = Some(begin(scratch));
                                    }
                                    if response.lost_focus() {
                                        if escape {
                                            editor.session = None;
                                        } else if editor.session.as_ref().is_some_and(|s| {
                                            s.parameter == parameter && s.buffer != shown
                                        }) {
                                            editor.commit_requested = true;
                                        } else if editor
                                            .session
                                            .as_ref()
                                            .is_some_and(|s| s.parameter == parameter)
                                        {
                                            editor.session = None;
                                        }
                                    }
                                    if let Some(unit) = row.details["unit_symbol"]
                                        .as_str()
                                        .filter(|u| !u.is_empty())
                                    {
                                        ui.weak(unit);
                                    }
                                });
                            }
                        }
                        ui.end_row();
                    }
                });
            let feedback = &editor.feedback;
            if !feedback.is_empty() {
                ui.label(egui::RichText::new(feedback).small());
            }
        });
}

/// Stable egui id of a parameter's text field.
fn parameter_field_id(parameter: &str) -> egui::Id {
    egui::Id::new(("occurrence_parameter_field", parameter))
}

fn parse_session_value(session: &ControlSession) -> Result<serde_json::Value, String> {
    if session.original_value.is_string() {
        Ok(serde_json::Value::String(session.buffer.clone()))
    } else {
        serde_json::from_str::<serde_json::Value>(session.buffer.trim())
            .map_err(|e| format!("Invalid value: {e}"))
    }
}

/// Validate the edit through the shared planner and queue the captured plan.
fn commit(world: &mut World, session: &ControlSession) -> Result<(), String> {
    if world
        .get_resource::<History>()
        .map(History::revision_token)
        .as_ref()
        != Some(&session.base_revision)
    {
        return Err("The design changed while this value was being edited. Edit it again to start from the current value.".into());
    }
    let value = parse_session_value(session)?;
    let plan = requests::preview(
        world,
        "core.occurrence_parameters",
        json!({"element_id":session.element_id,"overrides":{(session.parameter.clone()):value}}),
    )?;
    if !plan.can_commit() {
        return Err("The proposed change has unresolved validation refusals.".into());
    }
    queue_captured_plan(world, plan.plan_id()).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn process(world: &mut World, selected_id: Option<u64>) {
    let mut editor = std::mem::take(&mut world.resource_mut::<PropertyPanelData>().control_editor);
    editor.available = world
        .get_resource::<EditRequestRegistry>()
        .is_some_and(|r| r.contains("core.occurrence_parameters"));
    if editor
        .session
        .as_ref()
        .is_some_and(|s| Some(s.element_id) != selected_id)
    {
        editor.session = None;
        editor.commit_requested = false;
    }
    if editor.feedback_element != selected_id {
        editor.feedback.clear();
        editor.feedback_element = None;
    }
    if std::mem::take(&mut editor.commit_requested) {
        if let Some(session) = editor.session.take() {
            // One transaction: report the outcome; the next edit starts from
            // the then-current value and revision.
            editor.feedback_element = Some(session.element_id);
            editor.feedback = match commit(world, &session) {
                Ok(()) => {
                    if let Some(mut status) =
                        world.get_resource_mut::<crate::plugins::ui::StatusBarData>()
                    {
                        status.set_feedback(
                            format!(
                                "{} set to {}",
                                session.parameter.replace('_', " "),
                                session.buffer
                            ),
                            2.0,
                        );
                    }
                    String::new()
                }
                Err(error) => error,
            };
        }
    }
    world.resource_mut::<PropertyPanelData>().control_editor = editor;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::design_explanation::{ExplanationRow, ExplanationSection};

    fn explanation() -> DesignExplanation {
        let row = |parameter: &str, param_type: Value, value: Value| ExplanationRow {
            label: parameter.into(),
            text: value.to_string(),
            details: json!({
                "authority": "definition_parameter",
                "parameter": parameter,
                "param_type": param_type,
                "value": value,
                "unit_symbol": "mm",
                "editable": true,
            }),
        };
        DesignExplanation {
            element_id: 7,
            model_revision: Some(ModelRevision {
                document_id: "doc".into(),
                revision: 3,
            }),
            label: "Door".into(),
            sections: vec![ExplanationSection {
                title: "Controls".into(),
                rows: vec![
                    row("width", json!("Numeric"), json!(900.0)),
                    row("swing", json!({"Enum": ["in", "out"]}), json!("in")),
                ],
                omitted: 0,
            }],
            validation_sweep: None,
            limits: Vec::new(),
        }
    }

    fn frame(ctx: &egui::Context, editor: &mut OccurrenceControlEditor, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let explanation = explanation();
        let mut output = ctx.run_ui(input, |ui| draw(ui, &explanation, editor));
        output.textures_delta.clear();
    }

    #[test]
    fn typing_a_value_and_pressing_enter_requests_one_planner_commit() {
        let ctx = egui::Context::default();
        let mut editor = OccurrenceControlEditor {
            available: true,
            ..Default::default()
        };
        frame(&ctx, &mut editor, Vec::new());
        ctx.memory_mut(|m| m.request_focus(parameter_field_id("width")));
        frame(&ctx, &mut editor, Vec::new());
        assert!(!editor.commit_requested, "focusing alone commits nothing");
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        // Replace the value and press Enter.
        frame(
            &ctx,
            &mut editor,
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Text("1000".into()),
            ],
        );
        frame(&ctx, &mut editor, vec![key(egui::Key::Enter, true)]);
        let session = editor.session.as_ref().expect("an edit session for width");
        assert_eq!(session.element_id, 7);
        assert_eq!(session.parameter, "width");
        assert_eq!(session.buffer, "1000");
        assert_eq!(session.base_revision.revision, 3);
        assert!(editor.commit_requested, "Enter commits through the planner");
    }
}
