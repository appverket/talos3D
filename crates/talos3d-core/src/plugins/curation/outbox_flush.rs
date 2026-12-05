//! Platform-neutral inputs for periodic outbox delivery. Browser and native
//! flush systems differ only in how they run the future; the permission check
//! and the snapshot of host resources live here once. Delivery itself is always
//! [`HarnessIncidentStore::submit`], which enforces export permission,
//! credential/source binding and event-id idempotency.
use super::{
    reporting::{HarnessIncidentPolicy, HarnessIncidentStore},
    CurationConnection,
};
use crate::plugins::agent_skills::AgentCorpusConnection;
use bevy::prelude::*;

/// Everything `submit` needs, cloned out of the world.
pub(crate) struct FlushInputs {
    pub policy: HarnessIncidentPolicy,
    pub store: HarnessIncidentStore,
    pub connection: CurationConnection,
    pub corpus: AgentCorpusConnection,
}

impl FlushInputs {
    /// `None` unless the host currently permits export.
    pub(crate) fn from_world(world: &mut World) -> Option<Self> {
        if !world
            .get_resource::<HarnessIncidentPolicy>()
            .is_some_and(|p| p.export_enabled)
        {
            return None;
        }
        // A store created lazily by the first MCP call would miss reports
        // queued in a previous session, so create it here.
        world.init_resource::<HarnessIncidentStore>();
        Some(Self {
            policy: world.resource::<HarnessIncidentPolicy>().clone(),
            store: world.resource::<HarnessIncidentStore>().clone(),
            connection: world
                .get_resource::<CurationConnection>()
                .cloned()
                .unwrap_or_default(),
            corpus: world
                .get_resource::<AgentCorpusConnection>()
                .cloned()
                .unwrap_or_default(),
        })
    }

    pub(crate) async fn deliver(self) {
        let _ = self
            .store
            .submit(&self.policy, &self.connection, &self.corpus)
            .await;
    }
}
