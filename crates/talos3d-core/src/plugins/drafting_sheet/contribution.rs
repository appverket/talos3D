//! Domain contributions to the one normalized [`DrawingScene`].
//!
//! A capability registers a [`DrawingSceneContributor`] to add semantic
//! primitives (symbols, filled regions, labels) owned by authored entities. The
//! scene builder projects the contributions with the same view as every other
//! primitive, so the live lens and every export backend consume them unchanged.
//! Core knows no domain: a contributor returns world-space geometry and the
//! owning element id, nothing else.

use std::{collections::HashSet, sync::Arc};

use bevy::prelude::*;

use crate::plugins::{identity::ElementId, section_fill::HatchPattern};

use super::sheet::{SheetStroke, SheetView};

/// What a contributor may see about the scene being built.
#[derive(Debug, Clone, Copy)]
pub struct SceneScope<'a> {
    /// The view being projected.
    pub view: &'a SheetView,
    /// Policy bound to the active Draft, when the Draft has one. Contributors
    /// that belong to one policy contribute only for it.
    pub policy_id: Option<&'a str>,
    /// Elements the active Draft scopes into the scene; `None` is the legacy
    /// all-content projection.
    pub members: Option<&'a HashSet<ElementId>>,
    /// The scene backs the live viewport, where retained GPU presentations
    /// already draw some content; `false` for exports.
    pub live: bool,
}

impl SceneScope<'_> {
    /// Whether `element` belongs in this scene.
    #[must_use]
    pub fn includes(&self, element: ElementId) -> bool {
        self.members
            .is_none_or(|members| members.contains(&element))
    }
}

/// A world-space line owned by an authored element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContributedLine {
    /// Semantic owner.
    pub owner: ElementId,
    /// Start in world space.
    pub a: Vec3,
    /// End in world space.
    pub b: Vec3,
    /// Stroke class.
    pub stroke: SheetStroke,
}

/// A world-space filled region owned by an authored element.
#[derive(Debug, Clone, PartialEq)]
pub struct ContributedRegion {
    /// Semantic owner.
    pub owner: ElementId,
    /// Boundary ring in world space (not repeated at the end).
    pub ring: Vec<Vec3>,
    /// Fill pattern.
    pub pattern: HatchPattern,
}

/// A text label owned by an authored element.
#[derive(Debug, Clone, PartialEq)]
pub struct ContributedLabel {
    /// Semantic owner.
    pub owner: ElementId,
    /// Anchor (visual centre of the text) in world space.
    pub at: Vec3,
    /// Text content.
    pub text: String,
    /// Paper height in millimetres.
    pub height_mm: f32,
}

/// Everything one contributor adds to a scene.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneContribution {
    /// Symbol and linework primitives.
    pub lines: Vec<ContributedLine>,
    /// Filled regions.
    pub regions: Vec<ContributedRegion>,
    /// Labels.
    pub labels: Vec<ContributedLabel>,
}

/// A capability's contribution to the drawing scene. Must be a pure function of
/// the authored model: it runs when the scene is built (live rebuild or
/// export), never per frame.
pub trait DrawingSceneContributor: Send + Sync {
    /// Stable id, unique per registration.
    fn id(&self) -> &str;
    /// Add primitives for `scope`.
    fn contribute(&self, world: &World, scope: &SceneScope<'_>, out: &mut SceneContribution);
}

/// Registered contributors.
#[derive(Resource, Default, Clone)]
pub struct DrawingSceneContributors {
    entries: Vec<Arc<dyn DrawingSceneContributor>>,
}

impl DrawingSceneContributors {
    /// Register once; a repeated id is ignored.
    pub fn register(&mut self, contributor: impl DrawingSceneContributor + 'static) {
        if self.entries.iter().all(|c| c.id() != contributor.id()) {
            self.entries.push(Arc::new(contributor));
        }
    }

    /// Whether any contributor is registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Collect every contribution, in registration order.
    #[must_use]
    pub fn collect(&self, world: &World, scope: &SceneScope<'_>) -> SceneContribution {
        let mut out = SceneContribution::default();
        for contributor in &self.entries {
            contributor.contribute(world, scope, &mut out);
        }
        out
    }
}

/// Register `contributor` on `world` (safe to call from repeated startup).
pub fn register_drawing_scene_contributor(
    world: &mut World,
    contributor: impl DrawingSceneContributor + 'static,
) {
    world
        .get_resource_or_insert_with(DrawingSceneContributors::default)
        .register(contributor);
}
