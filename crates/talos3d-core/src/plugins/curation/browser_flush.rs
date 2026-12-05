//! Browser outbox flush. Reports recorded offline (or in a closed tab) sit in
//! durable browser storage; this system retries delivery while the page is
//! online. It only ever calls [`HarnessIncidentStore::submit`], so the host
//! export permission, credential/source binding and event-id idempotency are
//! enforced in exactly one place, shared with native hosts.
use super::{
    reporting::{HarnessIncidentPolicy, HarnessIncidentStore},
    CurationConnection,
};
use crate::plugins::agent_skills::AgentCorpusConnection;
use bevy::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

const FLUSH_INTERVAL_MS: f64 = 15_000.0;
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

fn browser_online() -> bool {
    web_sys::window().is_some_and(|w| w.navigator().on_line())
}

/// Periodically deliver pending reports. Does nothing unless the host has
/// authorized export; never blocks the frame (delivery runs on the browser
/// executor).
pub(crate) fn flush_browser_outbox(world: &mut World, mut last: Local<f64>) {
    let now = js_sys::Date::now();
    if now - *last < FLUSH_INTERVAL_MS {
        return;
    }
    *last = now;
    let exportable = world
        .get_resource::<HarnessIncidentPolicy>()
        .is_some_and(|p| p.export_enabled);
    if !exportable || !browser_online() || IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    // A store created lazily by the first MCP call would miss reports queued
    // in a previous page session, so create it here.
    world.init_resource::<HarnessIncidentStore>();
    let policy = world.resource::<HarnessIncidentPolicy>().clone();
    let store = world.resource::<HarnessIncidentStore>().clone();
    let connection = world
        .get_resource::<CurationConnection>()
        .cloned()
        .unwrap_or_default();
    let corpus = world
        .get_resource::<AgentCorpusConnection>()
        .cloned()
        .unwrap_or_default();
    wasm_bindgen_futures::spawn_local(async move {
        let _ = store.submit(&policy, &connection, &corpus).await;
        IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}
