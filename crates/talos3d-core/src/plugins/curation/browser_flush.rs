//! Browser outbox flush. Reports recorded offline (or in a closed tab) sit in
//! durable browser storage; this system retries delivery while the page is
//! online. It only ever calls [`HarnessIncidentStore::submit`], so the host
//! export permission, credential/source binding and event-id idempotency are
//! enforced in exactly one place, shared with native hosts.
use super::outbox_flush::FlushInputs;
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
    if !browser_online() || IN_FLIGHT.load(Ordering::SeqCst) {
        return;
    }
    let Some(inputs) = FlushInputs::from_world(world) else {
        return;
    };
    IN_FLIGHT.store(true, Ordering::SeqCst);
    wasm_bindgen_futures::spawn_local(async move {
        inputs.deliver().await;
        IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}
