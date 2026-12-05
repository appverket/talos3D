//! Automatic, durable presence of curator-released Definition libraries.
//!
//! Owner decision 2026-12-05 (curation agreement section 14, item 7): a
//! Definition library the hosted curator releases appears in the user's
//! Definition library without a rebuild and without a user action. The
//! delivery path is the existing signed corpus (`definition_library.v1`
//! assets, installed by the local corpus cache on desktop and by the release
//! poller in the browser). This module adds the generic missing pieces:
//!
//! * [`CuratorLibraryLedger`]: durable provenance per installed release
//!   (revision, first time this app saw the release, public artifact id and
//!   the element classes the release declares). It persists through the same
//!   [`IncidentBlobStore`] adapter the incident outbox uses (file on desktop,
//!   `localStorage` in the browser), so provenance survives restarts.
//! * [`CuratorReleaseInfo`]: the read model shown by the library UI and by MCP
//!   (`definition.library.list`, `discover_curated_paths` kind `definition`).
//!   Remedy lineage is resolved live from the signed
//!   [`CurationReleaseStore`] manifest, never copied from private incidents.
//! * Withdrawal: the release leaves the library when the signed index withdraws
//!   or replaces it, and also when the signed curation manifest tombstones its
//!   exact revision. The ledger keeps a bounded `Withdrawn` record.
//! * [`ReleasedLibraryAdmission`]: the extension point for a future
//!   "notify, then approve or reject before adding" step. Only
//!   [`AutoAdmit`] exists today.
//!
//! No component-specific knowledge lives here.
use bevy::prelude::*;
use std::sync::Arc;
use web_time::{SystemTime, UNIX_EPOCH};

use super::modeling::definition::CuratorReleaseInfo;

#[cfg(feature = "model-api")]
mod ledger;
#[cfg(feature = "model-api")]
pub use ledger::*;

/// Seconds since the Unix epoch on every target.
#[must_use]
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Decision of the admission step for a released library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseAdmission {
    /// Add the library to the user's Definition library now.
    Admit,
    /// Extension point, not implemented: hold the release, notify the user and
    /// wait for an explicit approve or reject.
    HoldForApproval,
    /// Do not add the library; the reason is shown to the user.
    Reject(String),
}

/// What an admission policy may inspect. Public identity only.
#[derive(Debug, Clone, Copy)]
pub struct ReleasedLibraryCandidate<'a> {
    /// Library identity.
    pub library_id: &'a str,
    /// Content hash of the released revision.
    pub revision: &'a str,
    /// Ids of the Definitions the release adds.
    pub definition_ids: &'a [&'a str],
}

/// Policy consulted before a released library is added to the registry.
///
/// Future "notify and approve or reject first": implement this trait, return
/// [`ReleaseAdmission::HoldForApproval`] while recording the candidate in a
/// pending list the UI and MCP can show, and re-deliver on approval. Delivery
/// already treats a non-`Admit` decision as "not installed yet" and retries on
/// the next sync, so no delivery change is needed.
pub trait ReleasedLibraryAdmissionPolicy: Send + Sync {
    /// Decide whether `candidate` is added now.
    fn decide(&self, candidate: &ReleasedLibraryCandidate<'_>) -> ReleaseAdmission;
}

/// The only policy today: curator-released libraries are added automatically.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoAdmit;

impl ReleasedLibraryAdmissionPolicy for AutoAdmit {
    fn decide(&self, _: &ReleasedLibraryCandidate<'_>) -> ReleaseAdmission {
        ReleaseAdmission::Admit
    }
}

/// Installed admission policy. Absent means [`AutoAdmit`].
#[derive(Resource, Clone)]
pub struct ReleasedLibraryAdmission(pub Arc<dyn ReleasedLibraryAdmissionPolicy>);

impl Default for ReleasedLibraryAdmission {
    fn default() -> Self {
        Self(Arc::new(AutoAdmit))
    }
}

/// Evaluate the installed policy for a candidate.
#[cfg(feature = "model-api")]
pub(crate) fn admission(
    world: &World,
    candidate: &ReleasedLibraryCandidate<'_>,
) -> ReleaseAdmission {
    world
        .get_resource::<ReleasedLibraryAdmission>()
        .map_or(ReleaseAdmission::Admit, |p| p.0.decide(candidate))
}

/// One-line, user-facing description of a release for the library UI.
#[must_use]
pub fn release_badge(info: &CuratorReleaseInfo) -> String {
    let revision: String = info.revision.chars().take(8).collect();
    let seen =
        chrono::DateTime::from_timestamp(i64::try_from(info.first_seen_unix).unwrap_or(0), 0)
            .map_or_else(String::new, |d| d.format("%Y-%m-%d").to_string());
    let mut text = format!("Curator release {revision}");
    if !seen.is_empty() {
        text.push_str(&format!(", received {seen}"));
    }
    match info.remedies.len() {
        0 => {}
        1 => text.push_str(", addresses 1 reported gap"),
        n => text.push_str(&format!(", addresses {n} reported gaps")),
    }
    text
}

/// Multi-line detail for tooltips and status.
#[must_use]
pub fn release_detail(info: &CuratorReleaseInfo) -> String {
    let mut lines = vec![release_badge(info), format!("Revision {}", info.revision)];
    if let Some(sequence) = info.release_sequence {
        lines.push(format!("Release sequence {sequence}"));
    }
    for key in &info.remedies {
        let fields: Vec<String> = key
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        lines.push(format!("Remedy: {}", fields.join(", ")));
    }
    lines.join("\n")
}
