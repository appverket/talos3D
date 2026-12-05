//! One redaction mechanism for credentials that must never become document,
//! project, MCP, export or share state.
//!
//! Two layers share this module:
//!
//! * [`Secret`] is the typed layer. A field of this type holds a credential at
//!   runtime, redacts itself in `Debug`/`Display`, and serializes as an empty
//!   string, so it cannot be written by any serde path.
//! * [`redact_secrets`] is the schema-less layer. It blanks any non-empty
//!   string stored under a credential-like key (`api_key`, `*_token`,
//!   `password`, ...) in arbitrary JSON. [`serialize_redacted_map`] and
//!   [`deserialize_scrubbed_map`] apply it at the serde boundary of free-form
//!   document state, so a credential written by any plugin or by an MCP
//!   `set_document_properties` call is dropped on both write and load.
//!
//! Credentials live only in process memory (seeded from the environment or
//! typed into the UI). Document state may keep a non-secret marker such as
//! `api_key_configured: true`.

use std::{borrow::Cow, cell::Cell, collections::HashMap, fmt};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Replacement text shown wherever a secret would otherwise appear.
pub const REDACTED: &str = "<redacted>";

/// A credential held at runtime only.
///
/// Serializes as `""` (never the value), so persisting or returning a struct
/// that contains it is safe by construction. Deserializing accepts a string so
/// that legacy payloads still parse; callers then decide whether to adopt or
/// drop it.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct Secret(String);

impl Secret {
    /// Wrap a credential.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrow the credential for the single point where it is used (an HTTP
    /// header, a provider call).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Mutable access for an edit field.
    pub fn expose_mut(&mut self) -> &mut String {
        &mut self.0
    }

    /// True when no credential is set (whitespace-only counts as unset).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_empty() {
            "Secret(unset)"
        } else {
            "Secret(<redacted>)"
        })
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str("")
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

/// Whether a JSON object key names a credential.
#[must_use]
pub fn is_secret_key(name: &str) -> bool {
    let key = name.to_ascii_lowercase().replace(['-', ' '], "_");
    key.contains("api_key")
        || key.contains("apikey")
        || key.contains("password")
        || key.contains("passwd")
        || key.contains("secret")
        || key.contains("credential")
        || key.contains("private_key")
        || matches!(
            key.as_str(),
            "token" | "authorization" | "bearer" | "auth_header"
        )
        || key.ends_with("_token")
}

/// Blank every populated credential under a credential-like key, in place.
/// Returns how many values were blanked; values are never inspected further or
/// reported.
pub fn redact_secrets(value: &mut Value) -> usize {
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, child)| {
                if is_secret_key(key) && is_populated_secret_value(child) {
                    *child = Value::String(String::new());
                    1
                } else {
                    redact_secrets(child)
                }
            })
            .sum(),
        Value::Array(items) => items.iter_mut().map(redact_secrets).sum(),
        _ => 0,
    }
}

fn is_populated_secret_value(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => false,
    }
}

/// True when [`redact_secrets`] would change `value`.
#[must_use]
pub fn contains_secrets(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, child)| {
            (is_secret_key(key) && is_populated_secret_value(child)) || contains_secrets(child)
        }),
        Value::Array(items) => items.iter().any(contains_secrets),
        _ => false,
    }
}

/// Redacted view of `value`; borrows when nothing needs redacting.
#[must_use]
pub fn redacted(value: &Value) -> Cow<'_, Value> {
    if contains_secrets(value) {
        let mut owned = value.clone();
        redact_secrets(&mut owned);
        Cow::Owned(owned)
    } else {
        Cow::Borrowed(value)
    }
}

/// Serde `serialize_with` for free-form `HashMap<String, Value>` state.
pub fn serialize_redacted_map<S: Serializer>(
    map: &HashMap<String, Value>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(map.iter().map(|(key, value)| (key, redacted(value))))
}

/// Serde `deserialize_with` for free-form `HashMap<String, Value>` state.
/// Drops credentials found in stored data and records the count so the
/// loader can persist the scrub (see [`take_scrubbed_count`]).
pub fn deserialize_scrubbed_map<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<HashMap<String, Value>, D::Error> {
    let mut map = HashMap::<String, Value>::deserialize(deserializer)?;
    let scrubbed: usize = map.values_mut().map(redact_secrets).sum();
    record_scrubbed(scrubbed);
    Ok(map)
}

thread_local! {
    static SCRUBBED_ON_LOAD: Cell<usize> = const { Cell::new(0) };
}

/// Note that `count` stored credentials were dropped while decoding.
pub fn record_scrubbed(count: usize) {
    if count > 0 {
        SCRUBBED_ON_LOAD.with(|cell| cell.set(cell.get().saturating_add(count)));
    }
}

/// Number of credentials dropped by decoding on this thread since the last
/// call. Loaders call this immediately after decoding to learn whether the
/// stored document must be rewritten.
pub fn take_scrubbed_count() -> usize {
    SCRUBBED_ON_LOAD.with(Cell::take)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn secret_never_serializes_or_prints_its_value() {
        let secret = Secret::new("sk-test-value");
        assert_eq!(serde_json::to_value(&secret).unwrap(), json!(""));
        assert!(!format!("{secret:?}{secret}").contains("sk-test-value"));
        assert_eq!(secret.expose(), "sk-test-value");
    }

    #[test]
    fn redact_secrets_blanks_credential_keys_at_any_depth() {
        let mut value = json!({
            "profiles": [{"api_key": "abc", "api_key_configured": true, "model": "m"}],
            "relay": {"access_token": "t", "max_tokens": 1600, "password": ""},
        });
        assert_eq!(redact_secrets(&mut value), 2);
        assert_eq!(value["profiles"][0]["api_key"], json!(""));
        assert_eq!(value["profiles"][0]["api_key_configured"], json!(true));
        assert_eq!(value["relay"]["max_tokens"], json!(1600));
        assert_eq!(value["relay"]["access_token"], json!(""));
        assert!(!contains_secrets(&value));
    }

    #[test]
    fn deserialize_scrubbed_map_counts_what_it_drops() {
        #[derive(Deserialize)]
        struct Holder {
            #[serde(deserialize_with = "deserialize_scrubbed_map")]
            map: HashMap<String, Value>,
        }
        take_scrubbed_count();
        let holder: Holder =
            serde_json::from_value(json!({"map": {"x": {"api_key": "k"}, "y": 1}})).unwrap();
        assert_eq!(holder.map["x"]["api_key"], json!(""));
        assert_eq!(take_scrubbed_count(), 1);
        assert_eq!(take_scrubbed_count(), 0);
    }
}
