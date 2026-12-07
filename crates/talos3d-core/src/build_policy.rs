//! One build-time policy for environment overrides that would redirect a
//! backend origin, a trust anchor, a credential source or a local discovery
//! location.
//!
//! A commercial (`desktop-release`) build must not let the process environment
//! change any of these. On macOS any process that can set the GUI environment
//! (`launchctl setenv`, a login item) could otherwise point the app at an
//! attacker's knowledge server or replace the keys that verify signed knowledge,
//! and the result would reach the user's agent as trusted content.
//!
//! Developer and internal builds (the `model-api-dev-hooks` feature, enabled by
//! the apps' `dev-hooks`) keep the overrides: the Dev app's `--target stage`
//! depends on them.
//!
//! Every such override is read through this module so the policy lives in one
//! place and no call site carries its own `cfg`:
//!
//! * [`endpoint_override`] / [`endpoint_override_os`]: the override, or `None`
//!   in a build that ignores it;
//! * [`pinned_or_override`]: the compiled-in value unless an override applies;
//! * [`EnvironmentOverrides`]: the same decision as a value, so a test can
//!   exercise both policies in one build.
//!
//! Harmless tuning (ports, local scratch directories, model names) does not go
//! through this module and stays environment-controlled.

use std::ffi::OsString;

/// Whether this build honours environment overrides of origins, trust anchors
/// and discovery locations.
pub const ENVIRONMENT_OVERRIDES_ENABLED: bool = cfg!(feature = "model-api-dev-hooks");

/// The two policies a build can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentOverrides {
    /// Developer and internal builds: a set variable wins over the pinned value.
    Honoured,
    /// Commercial builds: the compiled-in value always wins.
    Ignored,
}

impl EnvironmentOverrides {
    /// The policy compiled into this build.
    pub const BUILD: Self = if ENVIRONMENT_OVERRIDES_ENABLED {
        Self::Honoured
    } else {
        Self::Ignored
    };

    /// The override named `name`, read with `get`, or `None` when this policy
    /// ignores it or the value is blank.
    #[inline(always)]
    pub fn resolve<T>(self, name: &str, get: impl FnOnce(&str) -> Option<T>) -> Option<T>
    where
        T: AsRef<std::ffi::OsStr>,
    {
        match self {
            Self::Honoured => get(name).filter(|value| !value.as_ref().is_empty()),
            Self::Ignored => None,
        }
    }

    /// `pinned`, unless this policy honours a non-blank override.
    #[must_use]
    #[inline(always)]
    pub fn pinned_or(
        self,
        name: &str,
        pinned: &str,
        get: impl FnOnce(&str) -> Option<String>,
    ) -> String {
        self.resolve(name, get)
            .unwrap_or_else(|| pinned.to_string())
    }
}

/// The environment override `name`, or `None` in a build that ignores it.
#[must_use]
#[inline(always)]
pub fn endpoint_override(name: &str) -> Option<String> {
    EnvironmentOverrides::BUILD.resolve(name, |key| std::env::var(key).ok())
}

/// Like [`endpoint_override`] for values that are paths and need not be UTF-8.
#[must_use]
#[inline(always)]
pub fn endpoint_override_os(name: &str) -> Option<OsString> {
    EnvironmentOverrides::BUILD.resolve(name, |key| std::env::var_os(key))
}

/// `pinned`, unless this build honours a non-blank override in `name`.
#[must_use]
#[inline(always)]
pub fn pinned_or_override(name: &str, pinned: &str) -> String {
    EnvironmentOverrides::BUILD.pinned_or(name, pinned, |key| std::env::var(key).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINNED: &str = "https://pinned.example";

    fn hostile(_: &str) -> Option<String> {
        Some("https://attacker.example".into())
    }

    #[test]
    fn ignored_policy_returns_the_pinned_value() {
        let policy = EnvironmentOverrides::Ignored;
        assert_eq!(policy.pinned_or("X", PINNED, hostile), PINNED);
        assert_eq!(policy.resolve("X", hostile), None);
    }

    #[test]
    fn honoured_policy_prefers_a_non_blank_override() {
        let policy = EnvironmentOverrides::Honoured;
        assert_eq!(
            policy.pinned_or("X", PINNED, hostile),
            "https://attacker.example"
        );
        assert_eq!(
            policy.pinned_or("X", PINNED, |_| Some(String::new())),
            PINNED
        );
        assert_eq!(policy.pinned_or("X", PINNED, |_| None), PINNED);
    }

    /// The ambient environment obeys the policy compiled into this build.
    #[test]
    fn build_policy_applies_to_the_process_environment() {
        const NAME: &str = "TALOS3D_BUILD_POLICY_PROBE";
        std::env::set_var(NAME, "https://attacker.example");
        let resolved = pinned_or_override(NAME, PINNED);
        let raw = endpoint_override(NAME);
        let raw_os = endpoint_override_os(NAME);
        std::env::remove_var(NAME);
        if ENVIRONMENT_OVERRIDES_ENABLED {
            assert_eq!(resolved, "https://attacker.example");
            assert_eq!(raw.as_deref(), Some("https://attacker.example"));
            assert!(raw_os.is_some());
        } else {
            assert_eq!(resolved, PINNED);
            assert_eq!(raw, None);
            assert_eq!(raw_os, None);
        }
    }
}
