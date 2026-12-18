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
//! occurrence's placement. Any number may instead be an expression string
//! over [`PlanVariables`] (the occurrence's footprint and parameters), so one
//! symbol fits every size of its object; `repeat` draws a stroke group
//! several times (tread lines, shelves).

use std::f32::consts::TAU;

use bevy::math::{Vec2, Vec3};
use evalexpr::{
    Context, ContextWithMutableFunctions, ContextWithMutableVariables, Function, HashMapContext,
    Value as EvalValue,
};
use serde::{Deserialize, Serialize};

use super::definition::{Definition, DefinitionId, DefinitionLookup};

/// Upper bound on linework primitives in one symbol (nested ones included).
pub const MAX_PLAN_STROKES: usize = 512;
/// Upper bound on points in one polyline.
pub const MAX_POLYLINE_POINTS: usize = 2048;
/// Largest coordinate magnitude accepted, metres.
pub const MAX_PLAN_COORDINATE_M: f32 = 100.0;
/// Largest arc start or sweep angle, in degrees.
pub const MAX_PLAN_ANGLE_DEG: f32 = 720.0;
/// Longest accepted expression.
pub const MAX_PLAN_EXPRESSION_LEN: usize = 256;
/// Most iterations of one `repeat`.
pub const MAX_PLAN_REPEAT: usize = 100;
/// How deeply `repeat`s may nest.
pub const MAX_PLAN_REPEAT_DEPTH: usize = 2;
/// Most segments one evaluated symbol may produce.
pub const MAX_PLAN_SEGMENTS: usize = 20_000;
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

/// A number, or an expression evaluated against [`PlanVariables`], e.g.
/// `"width"`, `"max_x - 0.05"`, `"if(swing_out, -width, width)"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum PlanNumber {
    Value(f32),
    Expr(String),
}

impl From<f32> for PlanNumber {
    fn from(value: f32) -> Self {
        Self::Value(value)
    }
}

impl From<&str> for PlanNumber {
    fn from(expr: &str) -> Self {
        Self::Expr(expr.to_string())
    }
}

/// A plan point `[x, z]`.
pub type PlanPoint = [PlanNumber; 2];

/// One linework primitive in a plan symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlanStroke {
    /// Connected straight segments; `closed` joins the last point to the first.
    Polyline {
        points: Vec<PlanPoint>,
        #[serde(default)]
        closed: bool,
        #[serde(default)]
        weight: PlanLineWeight,
    },
    /// Circular arc from `start_deg`, sweeping `sweep_deg` (counter-clockwise
    /// seen from above, from local +x towards local -z).
    Arc {
        center: PlanPoint,
        radius: PlanNumber,
        start_deg: PlanNumber,
        sweep_deg: PlanNumber,
        #[serde(default)]
        weight: PlanLineWeight,
    },
    /// Full circle.
    Circle {
        center: PlanPoint,
        radius: PlanNumber,
        #[serde(default)]
        weight: PlanLineWeight,
    },
    /// `strokes` drawn `count` times, iteration `i` (0-based, available to
    /// expressions) offset by `i * step`.
    Repeat {
        count: PlanNumber,
        step: PlanPoint,
        strokes: Vec<PlanStroke>,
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
    /// Stencil group this item is listed under, such as "Kitchen" or
    /// "Furniture". A 3D object's own category wins over its symbol's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

/// Longest text parameter a symbol can read.
const MAX_TEXT_CHARS: usize = 64;

impl PlanVariable {
    /// A parameter value a symbol can use: a number or a flag.
    #[must_use]
    pub fn from_json(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::Bool(flag) => Some(Self::Flag(*flag)),
            serde_json::Value::String(text) if text.chars().count() <= MAX_TEXT_CHARS => {
                Some(Self::Text(text.clone()))
            }
            other => other.as_f64().map(Self::Number),
        }
    }
}

impl PlanLineWeight {
    /// On-screen stroke width of this weight in the live plan view, in
    /// logical pixels. Previews scale it down; exports map the weight to a
    /// sheet stroke instead.
    #[must_use]
    pub fn screen_width_px(self) -> f32 {
        match self {
            Self::Fine => 1.0,
            Self::Medium => 1.6,
            Self::Heavy => 2.6,
        }
    }
}

/// Per-occurrence mirroring of its plan symbol about the footprint centre:
/// `x` mirrors across the symbol's depth axis (e.g. a door's hinge side),
/// `z` across its width axis (e.g. a door's swing side).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "model-api", derive(schemars::JsonSchema))]
pub struct PlanFlip {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub x: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub z: bool,
}

impl PlanFlip {
    /// Whether either axis is mirrored.
    #[must_use]
    pub fn is_flipped(&self) -> bool {
        self.x || self.z
    }

    /// Serde helper: omit an unflipped value.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        !self.is_flipped()
    }
}

/// Evaluated linework: segments per line weight, local 3D coordinates on the
/// plan plane (`y = 0`).
pub type PlanSegments = Vec<(PlanLineWeight, Vec<(Vec3, Vec3)>)>;

/// Named values plan expressions read: the occurrence's footprint
/// (`min_x`, `max_x`, `min_z`, `max_z`, `min_y`, `max_y`, `width`, `depth`,
/// `height`, metres in the plan frame) and its Definition's numeric and
/// boolean parameters. Sorted, so equal variables give equal keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanVariables {
    values: Vec<(String, PlanVariable)>,
}

/// One plan variable value.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanVariable {
    Number(f64),
    Flag(bool),
    /// A choice such as a door's `"double"` or `"out"`.
    Text(String),
}

/// One variable's identity in an evaluation cache key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PlanKeyValue {
    Bits(u64),
    Text(String),
}

impl PlanVariables {
    /// Collect variables; a later value of the same name wins.
    #[must_use]
    pub fn new(values: impl IntoIterator<Item = (String, PlanVariable)>) -> Self {
        let mut map = std::collections::BTreeMap::new();
        for (name, value) in values {
            if is_identifier(&name) {
                map.insert(name, value);
            }
        }
        Self {
            values: map.into_iter().collect(),
        }
    }

    /// Footprint variables of a plan-frame box.
    #[must_use]
    pub fn footprint(min: Vec3, max: Vec3) -> Vec<(String, PlanVariable)> {
        let n = |name: &str, value: f32| (name.to_string(), PlanVariable::Number(value as f64));
        vec![
            n("min_x", min.x),
            n("max_x", max.x),
            n("min_y", min.y),
            n("max_y", max.y),
            n("min_z", min.z),
            n("max_z", max.z),
            n("width", max.x - min.x),
            n("height", max.y - min.y),
            n("depth", max.z - min.z),
        ]
    }

    /// A stable cache key.
    #[must_use]
    pub fn key(&self) -> Vec<(String, PlanKeyValue)> {
        self.values
            .iter()
            .map(|(name, value)| {
                let key = match value {
                    PlanVariable::Number(number) => PlanKeyValue::Bits(number.to_bits()),
                    PlanVariable::Flag(flag) => PlanKeyValue::Bits(u64::from(*flag) | (1 << 63)),
                    PlanVariable::Text(text) => PlanKeyValue::Text(text.clone()),
                };
                (name.clone(), key)
            })
            .collect()
    }

    fn context(&self) -> HashMapContext {
        let mut context = math_context();
        for (name, value) in &self.values {
            let value = match value {
                PlanVariable::Number(number) => EvalValue::Float(*number),
                PlanVariable::Flag(flag) => EvalValue::Boolean(*flag),
                PlanVariable::Text(text) => EvalValue::String(text.clone()),
            };
            let _ = context.set_value(name.clone(), value);
        }
        context
    }
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An `evalexpr` context with `pi` and the single-argument math functions
/// `sin`, `cos`, `tan` (radians), `sqrt`, `abs`, `floor`, `ceil`, `round`.
pub(crate) fn math_context() -> HashMapContext {
    let mut context = HashMapContext::new();
    let functions: [(&str, fn(f64) -> f64); 8] = [
        ("tan", f64::tan),
        ("sin", f64::sin),
        ("cos", f64::cos),
        ("sqrt", f64::sqrt),
        ("abs", f64::abs),
        ("floor", f64::floor),
        ("ceil", f64::ceil),
        ("round", f64::round),
    ];
    for (name, function) in functions {
        let _ = context.set_function(
            name.into(),
            Function::new(move |argument| Ok(EvalValue::Float(function(argument.as_number()?)))),
        );
    }
    let _ = context.set_value("pi".into(), EvalValue::Float(std::f64::consts::PI));
    context
}

impl PlanNumber {
    /// Validate a length or coordinate (within the symbol size limit).
    fn validate(&self) -> Result<(), String> {
        self.validate_within(
            MAX_PLAN_COORDINATE_M,
            "numbers must be finite and within 100",
        )
    }

    /// Validate an angle in degrees.
    fn validate_angle(&self) -> Result<(), String> {
        self.validate_within(
            MAX_PLAN_ANGLE_DEG,
            "angles must be finite and within 720 degrees",
        )
    }

    fn validate_within(&self, limit: f32, message: &str) -> Result<(), String> {
        match self {
            Self::Value(value) if value.is_finite() && value.abs() <= limit => Ok(()),
            Self::Value(_) => Err(message.into()),
            Self::Expr(expr) if expr.len() > MAX_PLAN_EXPRESSION_LEN => {
                Err("expression is too long".into())
            }
            Self::Expr(expr) => evalexpr::build_operator_tree(expr)
                .map(drop)
                .map_err(|error| format!("expression {expr:?}: {error}")),
        }
    }

    fn is_static(&self) -> bool {
        matches!(self, Self::Value(_))
    }
}

/// Evaluates numbers against one occurrence's variables, within budgets.
struct PlanEvaluator {
    context: HashMapContext,
    segments: usize,
}

impl PlanEvaluator {
    fn number(&self, number: &PlanNumber) -> Result<f32, String> {
        self.number_within(number, MAX_PLAN_COORDINATE_M)
    }

    fn angle(&self, number: &PlanNumber) -> Result<f32, String> {
        self.number_within(number, MAX_PLAN_ANGLE_DEG)
    }

    fn number_within(&self, number: &PlanNumber, limit: f32) -> Result<f32, String> {
        let value = match number {
            PlanNumber::Value(value) => *value,
            PlanNumber::Expr(expr) => evalexpr::eval_number_with_context(expr, &self.context)
                .map_err(|error| format!("expression {expr:?}: {error}"))?
                as f32,
        };
        if value.is_finite() && value.abs() <= limit {
            Ok(value)
        } else {
            Err(format!(
                "plan value {value} is not finite or exceeds {limit}"
            ))
        }
    }

    fn point(&self, point: &PlanPoint) -> Result<Vec2, String> {
        Ok(Vec2::new(self.number(&point[0])?, self.number(&point[1])?))
    }

    fn strokes(
        &mut self,
        strokes: &[PlanStroke],
        offset: Vec2,
        depth: usize,
        out: &mut Vec<(PlanLineWeight, Vec2, Vec2)>,
    ) -> Result<(), String> {
        for stroke in strokes {
            let before = out.len();
            match stroke {
                PlanStroke::Polyline {
                    points,
                    closed,
                    weight,
                } => {
                    let points = points
                        .iter()
                        .map(|point| self.point(point).map(|p| p + offset))
                        .collect::<Result<Vec<_>, _>>()?;
                    out.extend(points.windows(2).map(|pair| (*weight, pair[0], pair[1])));
                    if *closed {
                        if let (Some(last), Some(first)) = (points.last(), points.first()) {
                            out.push((*weight, *last, *first));
                        }
                    }
                }
                PlanStroke::Arc {
                    center,
                    radius,
                    start_deg,
                    sweep_deg,
                    weight,
                } => {
                    let radius = self.number(radius)?;
                    let sweep = self.angle(sweep_deg)?.clamp(-360.0, 360.0);
                    if radius > 0.0 && sweep != 0.0 {
                        arc_segments(
                            self.point(center)? + offset,
                            radius,
                            self.angle(start_deg)?.to_radians(),
                            sweep.to_radians(),
                            *weight,
                            out,
                        );
                    }
                }
                PlanStroke::Circle {
                    center,
                    radius,
                    weight,
                } => {
                    let radius = self.number(radius)?;
                    if radius > 0.0 {
                        arc_segments(self.point(center)? + offset, radius, 0.0, TAU, *weight, out);
                    }
                }
                PlanStroke::Repeat {
                    count,
                    step,
                    strokes,
                } => {
                    if depth >= MAX_PLAN_REPEAT_DEPTH {
                        return Err("repeats nest too deeply".into());
                    }
                    let count = self.number(count)?.round().max(0.0) as usize;
                    if count > MAX_PLAN_REPEAT {
                        return Err(format!("repeat count {count} exceeds {MAX_PLAN_REPEAT}"));
                    }
                    let outer = self.context.get_value("i").cloned();
                    for i in 0..count {
                        let _ = self
                            .context
                            .set_value("i".into(), EvalValue::Float(i as f64));
                        let step = self.point(step)?;
                        self.strokes(strokes, offset + step * i as f32, depth + 1, out)?;
                    }
                    let _ = self
                        .context
                        .set_value("i".into(), outer.unwrap_or(EvalValue::Float(0.0)));
                }
            }
            self.segments += out.len() - before;
            if self.segments > MAX_PLAN_SEGMENTS {
                return Err(format!("symbol exceeds {MAX_PLAN_SEGMENTS} segments"));
            }
        }
        Ok(())
    }
}

fn arc_segments(
    center: Vec2,
    radius: f32,
    start: f32,
    sweep: f32,
    weight: PlanLineWeight,
    out: &mut Vec<(PlanLineWeight, Vec2, Vec2)>,
) {
    let steps = ((sweep.abs() / ARC_STEP_RAD).ceil() as usize).max(4);
    // Seen from above, counter-clockwise runs from +x towards -z.
    let at = |angle: f32| center + radius * Vec2::new(angle.cos(), -angle.sin());
    let mut previous = at(start);
    for step in 1..=steps {
        let next = at(start + sweep * step as f32 / steps as f32);
        out.push((weight, previous, next));
        previous = next;
    }
}

impl PlanStroke {
    fn validate(&self, depth: usize, budget: &mut usize) -> Result<(), String> {
        *budget += 1;
        if *budget > MAX_PLAN_STROKES {
            return Err(format!(
                "plan linework has more than {MAX_PLAN_STROKES} strokes"
            ));
        }
        let points = |points: &[&PlanPoint]| {
            points
                .iter()
                .flat_map(|point| point.iter())
                .try_for_each(PlanNumber::validate)
        };
        match self {
            Self::Polyline {
                points: list,
                closed,
                ..
            } => {
                if list.len() < 2 || (*closed && list.len() < 3) {
                    return Err("a polyline needs 2 points (3 when closed)".into());
                }
                if list.len() > MAX_POLYLINE_POINTS {
                    return Err("a polyline has too many points".into());
                }
                points(&list.iter().collect::<Vec<_>>())
            }
            Self::Arc {
                center,
                radius,
                start_deg,
                sweep_deg,
                ..
            } => {
                points(&[center])?;
                radius.validate()?;
                start_deg.validate_angle()?;
                sweep_deg.validate_angle()?;
                match (radius, sweep_deg) {
                    (PlanNumber::Value(r), _) if *r <= 0.0 => Err("radius must be positive".into()),
                    (_, PlanNumber::Value(s)) if *s == 0.0 || s.abs() > 360.0 => {
                        Err("sweep must be non-zero and at most 360 degrees".into())
                    }
                    _ => Ok(()),
                }
            }
            Self::Circle { center, radius, .. } => {
                points(&[center])?;
                radius.validate()?;
                match radius {
                    PlanNumber::Value(r) if *r <= 0.0 => Err("radius must be positive".into()),
                    _ => Ok(()),
                }
            }
            Self::Repeat {
                count,
                step,
                strokes,
            } => {
                if depth >= MAX_PLAN_REPEAT_DEPTH {
                    return Err("repeats nest too deeply".into());
                }
                count.validate()?;
                points(&[step])?;
                strokes
                    .iter()
                    .try_for_each(|stroke| stroke.validate(depth + 1, budget))
            }
        }
    }

    fn is_static(&self) -> bool {
        let point = |p: &PlanPoint| p.iter().all(PlanNumber::is_static);
        match self {
            Self::Polyline { points, .. } => points.iter().all(point),
            Self::Arc {
                center,
                radius,
                start_deg,
                sweep_deg,
                ..
            } => {
                point(center)
                    && radius.is_static()
                    && start_deg.is_static()
                    && sweep_deg.is_static()
            }
            Self::Circle { center, radius, .. } => point(center) && radius.is_static(),
            Self::Repeat {
                count,
                step,
                strokes,
            } => count.is_static() && point(step) && strokes.iter().all(Self::is_static),
        }
    }
}

impl PlanRepresentation {
    /// Reject malformed linework before it is stored.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(category) = &self.category {
            let length = category.trim().chars().count();
            if length == 0 || length > 64 {
                return Err("plan category must be 1 to 64 characters".into());
            }
        }
        let mut count = 0;
        self.linework
            .iter()
            .enumerate()
            .try_for_each(|(index, stroke)| {
                stroke
                    .validate(0, &mut count)
                    .map_err(|error| format!("plan linework stroke {index}: {error}"))
            })
    }

    /// Whether this slot draws anything itself.
    #[must_use]
    pub fn has_linework(&self) -> bool {
        !self.linework.is_empty()
    }

    /// Whether the linework is the same for every occurrence.
    #[must_use]
    pub fn is_static(&self) -> bool {
        self.linework.iter().all(PlanStroke::is_static)
    }

    /// Evaluate the linework for one occurrence's variables.
    pub fn evaluate(&self, variables: &PlanVariables) -> Result<PlanSegments, String> {
        let mut evaluator = PlanEvaluator {
            context: variables.context(),
            segments: 0,
        };
        let mut flat = Vec::new();
        evaluator.strokes(&self.linework, Vec2::ZERO, 0, &mut flat)?;
        let mut by_weight: PlanSegments = Vec::new();
        for (weight, a, b) in flat {
            let index = match by_weight.iter().position(|(w, _)| *w == weight) {
                Some(index) => index,
                None => {
                    by_weight.push((weight, Vec::new()));
                    by_weight.len() - 1
                }
            };
            by_weight[index]
                .1
                .push((Vec3::new(a.x, 0.0, a.y), Vec3::new(b.x, 0.0, b.y)));
        }
        Ok(by_weight)
    }
}

/// Variables a symbol is evaluated with for one occurrence: its footprint,
/// the symbol's own parameter defaults, then the occurrence's resolved
/// parameters.
pub fn symbol_variables(
    defs: &(impl DefinitionLookup + ?Sized),
    symbol: &DefinitionId,
    identity: &super::occurrence::OccurrenceIdentity,
    bounds: Option<(Vec3, Vec3)>,
) -> PlanVariables {
    let parameters = |id: &DefinitionId, overrides: &super::definition::OverrideMap| {
        defs.resolve_params(id, overrides)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(name, param)| Some((name, PlanVariable::from_json(&param.value)?)))
            .collect::<Vec<_>>()
    };
    let mut values = bounds
        .map(|(min, max)| PlanVariables::footprint(min, max))
        .unwrap_or_default();
    values.extend(parameters(
        symbol,
        &super::definition::OverrideMap::default(),
    ));
    values.extend(parameters(&identity.definition_id, &identity.overrides));
    PlanVariables::new(values)
}

/// The linework that stands for occurrences of `definition` in a plan view:
/// its own, else its paired Definition's. Returns the Definition that owns the
/// linework.
#[must_use]
pub fn resolve_plan_symbol<'a>(
    lookup: &'a impl DefinitionLookup,
    definition: &'a Definition,
) -> Option<&'a Definition> {
    resolve_plan_symbol_with(|id| lookup.get(id), definition)
}

/// [`resolve_plan_symbol`] over any source of Definitions, such as a library.
pub fn resolve_plan_symbol_with<'a>(
    get: impl Fn(&DefinitionId) -> Option<&'a Definition>,
    definition: &'a Definition,
) -> Option<&'a Definition> {
    let plan = definition.body.plan.as_ref()?;
    if plan.has_linework() {
        return Some(definition);
    }
    let paired = get(plan.paired_definition.as_ref()?)?;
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
    use serde_json::json;

    fn plan(linework: serde_json::Value) -> PlanRepresentation {
        let plan: PlanRepresentation =
            serde_json::from_value(json!({ "linework": linework })).unwrap();
        plan.validate().unwrap();
        plan
    }

    fn weight(segments: &PlanSegments, weight: PlanLineWeight) -> &Vec<(Vec3, Vec3)> {
        &segments.iter().find(|(w, _)| *w == weight).unwrap().1
    }

    fn door_variables(width: f32, swing_out: bool) -> PlanVariables {
        let mut values = PlanVariables::footprint(
            Vec3::new(-width / 2.0, 0.0, -0.05),
            Vec3::new(width / 2.0, 2.1, 0.05),
        );
        values.push(("swing_out".into(), PlanVariable::Flag(swing_out)));
        PlanVariables::new(values)
    }

    #[test]
    fn closed_polyline_and_arcs_tessellate() {
        let plan = plan(json!([
            {"type": "polyline", "points": [[0.0, 0.0], [0.6, 0.0], [0.6, 0.6], [0.0, 0.6]], "closed": true},
            {"type": "arc", "center": [0.0, 0.0], "radius": 0.9, "start_deg": 0.0, "sweep_deg": 90.0, "weight": "fine"}
        ]));
        assert!(plan.is_static());
        let segments = plan.evaluate(&PlanVariables::default()).unwrap();
        assert_eq!(weight(&segments, PlanLineWeight::Medium).len(), 4);
        let fine = weight(&segments, PlanLineWeight::Fine);
        assert_eq!(fine.len(), 12, "90 degrees at 7.5 degree steps");
        // Counter-clockwise from above: +x towards -z.
        let end = fine.last().unwrap().1;
        assert!(end.x.abs() < 1e-5 && (end.z + 0.9).abs() < 1e-5);
        assert!(fine.iter().all(|(a, b)| a.y == 0.0 && b.y == 0.0));
    }

    #[test]
    fn a_door_symbol_fits_each_width_and_swing() {
        // Leaf and quarter-circle swing from the hinge jamb at min_x.
        let plan = plan(json!([
            {"type": "polyline", "weight": "medium",
             "points": [["min_x", 0.0], ["min_x", "if(swing_out, width, -width)"]]},
            {"type": "arc", "weight": "fine", "center": ["min_x", 0.0], "radius": "width",
             "start_deg": 0.0, "sweep_deg": "if(swing_out, -90, 90)"}
        ]));
        assert!(!plan.is_static());
        for (width, out) in [(0.8_f32, false), (1.0, true)] {
            let segments = plan.evaluate(&door_variables(width, out)).unwrap();
            let leaf = weight(&segments, PlanLineWeight::Medium)[0];
            let side = if out { 1.0 } else { -1.0 };
            assert!((leaf.1 - Vec3::new(-width / 2.0, 0.0, side * width)).length() < 1e-5);
            let arc = weight(&segments, PlanLineWeight::Fine);
            assert!((arc[0].0 - Vec3::new(width / 2.0, 0.0, 0.0)).length() < 1e-5);
            assert!(
                (arc.last().unwrap().1 - leaf.1).length() < 1e-4,
                "arc meets the leaf"
            );
        }
        assert_ne!(
            door_variables(0.8, false).key(),
            door_variables(0.8, true).key()
        );
    }

    #[test]
    fn text_parameters_choose_double_leaves_and_swing() {
        // One symbol: a leaf per jamb when the door is double, each half the
        // width; the swing side follows the text choice.
        let plan = plan(json!([
            {"type": "polyline", "points": [["min_x", 0.0],
                ["min_x", "if(swing == \"out\", 1, -1) * width / if(leaf_type == \"double\", 2, 1)"]]},
            {"type": "repeat", "count": "if(leaf_type == \"double\", 1, 0)", "step": [0, 0], "strokes": [
                {"type": "polyline", "points": [["max_x", 0.0],
                    ["max_x", "if(swing == \"out\", 1, -1) * width / 2"]]}]}
        ]));
        let door = |leaf_type: &str, swing: &str| {
            let mut values =
                PlanVariables::footprint(Vec3::new(-0.9, 0.0, -0.05), Vec3::new(0.9, 2.1, 0.05));
            for (name, value) in [("leaf_type", leaf_type), ("swing", swing)] {
                values.push((name.into(), PlanVariable::from_json(&json!(value)).unwrap()));
            }
            PlanVariables::new(values)
        };
        let leaves = |variables: &PlanVariables| {
            weight(&plan.evaluate(variables).unwrap(), PlanLineWeight::Medium).clone()
        };
        let single = leaves(&door("single", "in"));
        assert_eq!(single.len(), 1);
        assert!((single[0].1 - Vec3::new(-0.9, 0.0, -1.8)).length() < 1e-5);
        let double = leaves(&door("double", "out"));
        assert_eq!(double.len(), 2);
        assert!((double[0].1 - Vec3::new(-0.9, 0.0, 0.9)).length() < 1e-5);
        assert!((double[1].1 - Vec3::new(0.9, 0.0, 0.9)).length() < 1e-5);
        assert_ne!(door("double", "out").key(), door("double", "in").key());
    }

    #[test]
    fn arcs_may_start_anywhere_on_the_circle() {
        let plan = plan(json!([
            {"type": "arc", "center": [0, 0], "radius": 0.45, "start_deg": 180, "sweep_deg": -90}
        ]));
        let segments = plan.evaluate(&PlanVariables::default()).unwrap();
        let arc = weight(&segments, PlanLineWeight::Medium);
        assert!((arc[0].0 - Vec3::new(-0.45, 0.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn repeat_draws_tread_lines_with_the_index() {
        let plan = plan(json!([
            {"type": "repeat", "count": "floor(depth / 0.25)", "step": [0.0, 0.25], "strokes": [
                {"type": "polyline", "points": [["min_x", "min_z"], ["max_x - 0.01 * i", "min_z"]]}
            ]}
        ]));
        let variables = PlanVariables::new(PlanVariables::footprint(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 3.0, 2.5),
        ));
        let segments = plan.evaluate(&variables).unwrap();
        let lines = weight(&segments, PlanLineWeight::Medium);
        assert_eq!(lines.len(), 10);
        assert!((lines[3].0.z - 0.75).abs() < 1e-5);
        assert!((lines[3].1.x - 0.97).abs() < 1e-5);
    }

    #[test]
    fn malformed_linework_and_evaluation_failures_are_reported() {
        for stroke in [
            json!({"type": "polyline", "points": [[0.0, 0.0]]}),
            json!({"type": "polyline", "points": [[0.0, 0.0], [1000.0, 1.0]]}),
            json!({"type": "polyline", "points": [[0.0, 0.0], ["(width", 1.0]]}),
            json!({"type": "circle", "center": [0.0, 0.0], "radius": 0.0}),
            json!({"type": "arc", "center": [0.0, 0.0], "radius": 1.0, "start_deg": 0.0, "sweep_deg": 0.0}),
            json!({"type": "repeat", "count": 2, "step": [0, 0], "strokes": [
                {"type": "repeat", "count": 2, "step": [0, 0], "strokes": [
                    {"type": "repeat", "count": 2, "step": [0, 0], "strokes": []}]}]}),
        ] {
            let plan: PlanRepresentation =
                serde_json::from_value(json!({ "linework": [stroke.clone()] })).unwrap();
            assert!(plan.validate().is_err(), "{stroke}");
        }
        let unknown = plan(json!([{"type": "circle", "center": [0, 0], "radius": "missing"}]));
        assert!(unknown.evaluate(&PlanVariables::default()).is_err());
        let huge = plan(
            json!([{"type": "repeat", "count": 100, "step": [0, 0], "strokes": [
            {"type": "repeat", "count": 100, "step": [0, 0], "strokes": [
                {"type": "circle", "center": [0, 0], "radius": 1}]}]}]),
        );
        assert!(huge.evaluate(&PlanVariables::default()).is_err());
    }

    #[test]
    fn wire_form_is_compact_and_tagged() {
        let plan = PlanRepresentation {
            category: None,
            linework: vec![PlanStroke::Circle {
                center: [0.3.into(), "width / 2".into()],
                radius: 0.25.into(),
                weight: PlanLineWeight::default(),
            }],
            paired_definition: Some(DefinitionId("washer_3d".into())),
        };
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["linework"][0]["type"], "circle");
        assert_eq!(json["linework"][0]["center"][1], "width / 2");
        assert_eq!(json["linework"][0]["weight"], "medium");
        assert_eq!(json["paired_definition"], "washer_3d");
        let back: PlanRepresentation = serde_json::from_value(json).unwrap();
        assert_eq!(back, plan);
        let empty = serde_json::to_value(PlanRepresentation::default()).unwrap();
        assert_eq!(empty, serde_json::json!({}));
    }
}
