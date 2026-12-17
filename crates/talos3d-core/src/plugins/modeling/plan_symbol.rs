//! 2D plan representation of a Definition.
//!
//! A Definition may carry the linework that stands for it in a plan view
//! (a furniture or appliance symbol, a fixture outline) and may name the
//! Definition it pairs with: a 3D object names its plan symbol, a symbol names
//! the 3D object it stands for. Core treats the linework as generic drafting
//! data; which symbols exist and what they mean is library content.
//!
//! Coordinates are metres in the Definition's local frame seen from above:
//! `[x, z]` maps to local `(x, 0, z)`, so a symbol rotates and moves with its
//! occurrence's placement.

use std::f32::consts::TAU;

use bevy::math::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use super::definition::{Definition, DefinitionId, DefinitionLookup};

/// Upper bound on linework primitives in one symbol.
pub const MAX_PLAN_STROKES: usize = 512;
/// Upper bound on points in one polyline.
pub const MAX_POLYLINE_POINTS: usize = 2048;
/// Largest coordinate magnitude accepted, metres.
pub const MAX_PLAN_COORDINATE_M: f32 = 100.0;
/// Arc tessellation step, radians (7.5°).
const ARC_STEP_RAD: f32 = TAU / 48.0;

/// Drawing line weight of a plan stroke.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PlanLineWeight {
    /// Secondary detail: doors' swing arcs, fixture interiors.
    Fine,
    /// Object outlines.
    #[default]
    Medium,
    /// Emphasised outlines.
    Heavy,
}

/// One linework primitive in a plan symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlanStroke {
    /// Connected straight segments; `closed` joins the last point to the first.
    Polyline {
        points: Vec<[f32; 2]>,
        #[serde(default)]
        closed: bool,
        #[serde(default)]
        weight: PlanLineWeight,
    },
    /// Circular arc from `start_deg`, sweeping `sweep_deg` (counter-clockwise
    /// seen from above, from local +x towards local -z).
    Arc {
        center: [f32; 2],
        radius: f32,
        start_deg: f32,
        sweep_deg: f32,
        #[serde(default)]
        weight: PlanLineWeight,
    },
    /// Full circle.
    Circle {
        center: [f32; 2],
        radius: f32,
        #[serde(default)]
        weight: PlanLineWeight,
    },
}

/// The plan representation slot of a Definition body.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct PlanRepresentation {
    /// Linework drawn for occurrences of this Definition in a plan view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linework: Vec<PlanStroke>,
    /// The Definition this one pairs with: a 3D object's plan symbol, or the
    /// 3D object a plan symbol stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_definition: Option<DefinitionId>,
}

fn finite_point(point: [f32; 2]) -> bool {
    point
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_PLAN_COORDINATE_M)
}

fn plan_point(point: [f32; 2]) -> Vec2 {
    Vec2::new(point[0], point[1])
}

impl PlanStroke {
    /// Line weight of this stroke.
    #[must_use]
    pub fn weight(&self) -> PlanLineWeight {
        match self {
            Self::Polyline { weight, .. }
            | Self::Arc { weight, .. }
            | Self::Circle { weight, .. } => *weight,
        }
    }

    fn validate(&self, index: usize) -> Result<(), String> {
        let fail = |reason: &str| Err(format!("plan linework stroke {index}: {reason}"));
        match self {
            Self::Polyline { points, closed, .. } => {
                if points.len() < 2 {
                    return fail("a polyline needs at least 2 points");
                }
                if *closed && points.len() < 3 {
                    return fail("a closed polyline needs at least 3 points");
                }
                if points.len() > MAX_POLYLINE_POINTS {
                    return fail("too many points");
                }
                if !points.iter().copied().all(finite_point) {
                    return fail("points must be finite metres within 100 m");
                }
            }
            Self::Arc {
                center,
                radius,
                start_deg,
                sweep_deg,
                ..
            } => {
                if !finite_point(*center) || !start_deg.is_finite() || !sweep_deg.is_finite() {
                    return fail("arc values must be finite");
                }
                if !(*radius > 0.0 && *radius <= MAX_PLAN_COORDINATE_M) {
                    return fail("radius must be positive and within 100 m");
                }
                if *sweep_deg == 0.0 || sweep_deg.abs() > 360.0 {
                    return fail("sweep must be non-zero and at most 360 degrees");
                }
            }
            Self::Circle { center, radius, .. } => {
                if !finite_point(*center) {
                    return fail("center must be finite");
                }
                if !(*radius > 0.0 && *radius <= MAX_PLAN_COORDINATE_M) {
                    return fail("radius must be positive and within 100 m");
                }
            }
        }
        Ok(())
    }

    /// Straight segments approximating this stroke, in plan coordinates.
    pub fn segments(&self, out: &mut Vec<(Vec2, Vec2)>) {
        match self {
            Self::Polyline { points, closed, .. } => {
                out.extend(
                    points
                        .windows(2)
                        .map(|pair| (plan_point(pair[0]), plan_point(pair[1]))),
                );
                if *closed {
                    if let (Some(last), Some(first)) = (points.last(), points.first()) {
                        out.push((plan_point(*last), plan_point(*first)));
                    }
                }
            }
            Self::Arc {
                center,
                radius,
                start_deg,
                sweep_deg,
                ..
            } => arc_segments(
                plan_point(*center),
                *radius,
                start_deg.to_radians(),
                sweep_deg.to_radians(),
                out,
            ),
            Self::Circle { center, radius, .. } => {
                arc_segments(plan_point(*center), *radius, 0.0, TAU, out);
            }
        }
    }
}

fn arc_segments(center: Vec2, radius: f32, start: f32, sweep: f32, out: &mut Vec<(Vec2, Vec2)>) {
    let steps = ((sweep.abs() / ARC_STEP_RAD).ceil() as usize).max(4);
    // Seen from above, counter-clockwise runs from +x towards -z.
    let at = |angle: f32| center + radius * Vec2::new(angle.cos(), -angle.sin());
    let mut previous = at(start);
    for step in 1..=steps {
        let next = at(start + sweep * step as f32 / steps as f32);
        out.push((previous, next));
        previous = next;
    }
}

impl PlanRepresentation {
    /// Reject malformed linework before it is stored.
    pub fn validate(&self) -> Result<(), String> {
        if self.linework.len() > MAX_PLAN_STROKES {
            return Err(format!(
                "plan linework has {} strokes; at most {MAX_PLAN_STROKES} are allowed",
                self.linework.len()
            ));
        }
        self.linework
            .iter()
            .enumerate()
            .try_for_each(|(index, stroke)| stroke.validate(index))
    }

    /// Whether this slot draws anything itself.
    #[must_use]
    pub fn has_linework(&self) -> bool {
        !self.linework.is_empty()
    }

    /// Segments per line weight, in local 3D coordinates on the plan plane.
    #[must_use]
    pub fn local_segments(&self) -> Vec<(PlanLineWeight, Vec<(Vec3, Vec3)>)> {
        let mut by_weight: Vec<(PlanLineWeight, Vec<(Vec3, Vec3)>)> = Vec::new();
        let mut scratch = Vec::new();
        for stroke in &self.linework {
            scratch.clear();
            stroke.segments(&mut scratch);
            let weight = stroke.weight();
            let index = match by_weight.iter().position(|(w, _)| *w == weight) {
                Some(index) => index,
                None => {
                    by_weight.push((weight, Vec::new()));
                    by_weight.len() - 1
                }
            };
            by_weight[index].1.extend(
                scratch
                    .iter()
                    .map(|(a, b)| (Vec3::new(a.x, 0.0, a.y), Vec3::new(b.x, 0.0, b.y))),
            );
        }
        by_weight
    }
}

/// The linework that stands for occurrences of `definition` in a plan view:
/// its own, else its paired Definition's. Returns the Definition that owns the
/// linework.
#[must_use]
pub fn resolve_plan_symbol<'a>(
    lookup: &'a impl DefinitionLookup,
    definition: &'a Definition,
) -> Option<&'a Definition> {
    let plan = definition.body.plan.as_ref()?;
    if plan.has_linework() {
        return Some(definition);
    }
    let paired = lookup.get(plan.paired_definition.as_ref()?)?;
    paired
        .body
        .plan
        .as_ref()
        .is_some_and(PlanRepresentation::has_linework)
        .then_some(paired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_polyline_and_arcs_tessellate() {
        let plan = PlanRepresentation {
            linework: vec![
                PlanStroke::Polyline {
                    points: vec![[0.0, 0.0], [0.6, 0.0], [0.6, 0.6], [0.0, 0.6]],
                    closed: true,
                    weight: PlanLineWeight::Medium,
                },
                PlanStroke::Arc {
                    center: [0.0, 0.0],
                    radius: 0.9,
                    start_deg: 0.0,
                    sweep_deg: 90.0,
                    weight: PlanLineWeight::Fine,
                },
            ],
            paired_definition: None,
        };
        plan.validate().unwrap();
        let groups = plan.local_segments();
        assert_eq!(groups.len(), 2);
        let medium = &groups
            .iter()
            .find(|(w, _)| *w == PlanLineWeight::Medium)
            .unwrap()
            .1;
        assert_eq!(medium.len(), 4, "closed square has four sides");
        let fine = &groups
            .iter()
            .find(|(w, _)| *w == PlanLineWeight::Fine)
            .unwrap()
            .1;
        assert_eq!(fine.len(), 12, "90 degrees at 7.5 degree steps");
        // Counter-clockwise from above: +x towards -z.
        let end = fine.last().unwrap().1;
        assert!(end.x.abs() < 1e-5 && (end.z + 0.9).abs() < 1e-5);
        assert!(fine.iter().all(|(a, b)| a.y == 0.0 && b.y == 0.0));
    }

    #[test]
    fn malformed_linework_is_rejected() {
        let bad = |stroke| PlanRepresentation {
            linework: vec![stroke],
            paired_definition: None,
        };
        for stroke in [
            PlanStroke::Polyline {
                points: vec![[0.0, 0.0]],
                closed: false,
                weight: PlanLineWeight::Medium,
            },
            PlanStroke::Polyline {
                points: vec![[0.0, 0.0], [f32::NAN, 1.0]],
                closed: false,
                weight: PlanLineWeight::Medium,
            },
            PlanStroke::Circle {
                center: [0.0, 0.0],
                radius: 0.0,
                weight: PlanLineWeight::Medium,
            },
            PlanStroke::Arc {
                center: [0.0, 0.0],
                radius: 1.0,
                start_deg: 0.0,
                sweep_deg: 0.0,
                weight: PlanLineWeight::Medium,
            },
        ] {
            assert!(bad(stroke).validate().is_err());
        }
    }

    #[test]
    fn wire_form_is_compact_and_tagged() {
        let plan = PlanRepresentation {
            linework: vec![PlanStroke::Circle {
                center: [0.3, 0.3],
                radius: 0.25,
                weight: PlanLineWeight::default(),
            }],
            paired_definition: Some(DefinitionId("washer_3d".into())),
        };
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["linework"][0]["type"], "circle");
        assert_eq!(json["linework"][0]["weight"], "medium");
        assert_eq!(json["paired_definition"], "washer_3d");
        let back: PlanRepresentation = serde_json::from_value(json).unwrap();
        assert_eq!(back, plan);
        let empty = serde_json::to_value(PlanRepresentation::default()).unwrap();
        assert_eq!(empty, serde_json::json!({}));
    }
}
