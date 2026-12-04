//! Bounded, account-scoped in-memory snapshots. Handles are transport references,
//! never durable storage receipts. Opening uses the ordinary persistence loader.
use super::*;
use crate::plugins::agent_skills::AgentCorpusConnection;
use bevy::platform::time::Instant;
use std::{collections::VecDeque, sync::Arc, time::Duration};

const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_CAPTURE_BYTES: usize = 64 * 1024 * 1024;
const MAX_CAPTURES: usize = 4;
const LIFETIME: Duration = Duration::from_secs(15 * 60);

struct Capture {
    id: String,
    bytes: Arc<[u8]>,
    created: Instant,
}

#[derive(Resource, Default)]
pub(super) struct Captures {
    scope: Option<blake3::Hash>,
    entries: VecDeque<Capture>,
    bytes: usize,
}

fn scope(connection: Option<&AgentCorpusConnection>) -> Option<blake3::Hash> {
    connection.map(|c| {
        // Never expose or retain credentials in a snapshot reference.
        let mut h = blake3::Hasher::new();
        for field in [c.base_url.as_str(), c.bearer_token.as_deref().unwrap_or("")] {
            h.update(&(field.len() as u64).to_le_bytes());
            h.update(field.as_bytes());
        }
        h.finalize()
    })
}

impl Captures {
    fn set_scope(&mut self, scope: Option<blake3::Hash>) {
        if self.scope != scope {
            self.entries.clear();
            self.bytes = 0;
            self.scope = scope;
        }
    }

    fn pop(&mut self) {
        if let Some(old) = self.entries.pop_front() {
            self.bytes -= old.bytes.len();
        }
    }

    fn expire(&mut self, now: Instant) {
        while self
            .entries
            .front()
            .is_some_and(|c| now.duration_since(c.created) >= LIFETIME)
        {
            self.pop();
        }
    }

    fn insert(&mut self, bytes: Vec<u8>, now: Instant) -> Result<Value, String> {
        if bytes.len() > MAX_CAPTURE_BYTES {
            return Err("Snapshot exceeds the 64 MiB capture limit".into());
        }
        self.expire(now);
        while self.entries.len() >= MAX_CAPTURES || self.bytes + bytes.len() > MAX_BYTES {
            self.pop();
        }
        let id = uuid::Uuid::new_v4().to_string();
        let result = json!({"capture_id":id,"byte_length":bytes.len(),
            "content_blake3":blake3::hash(&bytes).to_hex().to_string(),
            "expires_in_seconds":LIFETIME.as_secs(),"durably_stored":false,
            "next_tool":"project_open","next_arguments":{"capture_id":id},
            "note":"Temporary browser snapshot; expires after 15 minutes, account change, page reload or cache eviction. Not a saved project."});
        self.bytes += bytes.len();
        self.entries.push_back(Capture {
            id,
            bytes: bytes.into(),
            created: now,
        });
        Ok(result)
    }

    fn get(&mut self, id: &str, now: Instant) -> Result<Arc<[u8]>, String> {
        self.expire(now);
        self.entries.iter().find(|c| c.id == id).map(|c| c.bytes.clone())
            .ok_or_else(|| "Snapshot reference expired or is unavailable in this browser session; capture again".into())
    }
}

// No scene work or hashing on idle frames. Observe logout even if no MCP call
// occurs between logout and signing back in with the same account.
pub(super) fn invalidate_on_connection_change(
    connection: Option<Res<AgentCorpusConnection>>,
    mut captures: ResMut<Captures>,
) {
    if connection.as_ref().is_some_and(|c| c.is_changed())
        || (connection.is_none() && captures.scope.is_some())
    {
        captures.set_scope(scope(connection.as_deref()));
    }
}

fn refresh_scope(world: &mut World) {
    let current = scope(world.get_resource::<AgentCorpusConnection>());
    world.init_resource::<Captures>();
    world.resource_mut::<Captures>().set_scope(current);
}

pub(super) fn capture(world: &mut World, bytes: Vec<u8>) -> Result<Value, String> {
    refresh_scope(world);
    world
        .resource_mut::<Captures>()
        .insert(bytes, Instant::now())
}

pub(super) fn resolve(world: &mut World, id: &str) -> Result<Arc<[u8]>, String> {
    refresh_scope(world);
    world.resource_mut::<Captures>().get(id, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_preserve_bytes_and_are_bounded_and_expiring() {
        let mut c = Captures::default();
        let now = Instant::now();
        let original: Vec<_> = (0..=255).cycle().take(512_000).collect();
        let first = c.insert(original.clone(), now).unwrap();
        let id = first["capture_id"].as_str().unwrap();
        assert_eq!(&*c.get(id, now).unwrap(), &original);
        assert!(!first["durably_stored"].as_bool().unwrap());
        assert!(first.get("json").is_none());
        for _ in 0..MAX_CAPTURES {
            c.insert(vec![42], now).unwrap();
        }
        assert!(c.get(id, now).is_err());
        assert_eq!(c.bytes, MAX_CAPTURES);
        c.expire(now + LIFETIME);
        assert_eq!(c.bytes, 0);
        assert!(c.entries.is_empty());
    }

    #[test]
    fn scope_changes_invalidate_references_without_exposing_credentials() {
        let mut w = World::new();
        w.insert_resource(AgentCorpusConnection {
            base_url: "https://example.test".into(),
            bearer_token: Some("account-a-secret".into()),
            ..default()
        });
        let result = capture(&mut w, vec![1, 2, 3]).unwrap();
        assert!(!result.to_string().contains("secret"));
        let id = result["capture_id"].as_str().unwrap();
        assert_eq!(&*resolve(&mut w, id).unwrap(), &[1, 2, 3]);
        w.resource_mut::<AgentCorpusConnection>().bearer_token = Some("account-b-secret".into());
        assert!(resolve(&mut w, id).is_err());
        w.resource_mut::<AgentCorpusConnection>().bearer_token = Some("account-a-secret".into());
        assert!(resolve(&mut w, id).is_err());
    }
}
