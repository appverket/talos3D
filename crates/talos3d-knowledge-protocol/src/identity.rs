//! Kind-aware asset identity.
//!
//! The runtime registers every portable asset under its own *runtime id* (a
//! library id, a passage reference, an assembly type, ...). Runtime ids are
//! free-form: two kinds may legitimately share one (an element class and an
//! assembly type with the same name), and some contain characters the corpus
//! asset id grammar `^[A-Za-z0-9._/-]{1,160}$` does not admit (a `:`).
//!
//! The corpus keeps one flat, immutable namespace of *asset ids*. This module
//! maps between the two without changing that grammar or any released id:
//!
//! * the **plain** form is the runtime id itself, used whenever the grammar
//!   admits it and nobody else already holds it (nothing is renamed);
//! * the **qualified** form `"{kind}/{escaped runtime id}"` is a reversible,
//!   kind-owned alias used otherwise. Within the escaped part `.` is written
//!   `..` and every other byte outside `[A-Za-z0-9_/-]` is written `.xx`
//!   (two lowercase hex digits), so the encoding is injective.
//!
//! Decoding is a pure function of `(kind, asset id)`: the runtime id an asset
//! stands for is derived from its own id, never looked up, so a client that
//! only holds the asset can always resolve it. A qualifier is only honoured
//! for the asset's own kind; an id qualified for another kind is rejected at
//! admission so no kind can squat another kind's namespace.
use std::borrow::Cow;

use crate::KINDS;

/// Longest asset id the envelope grammar admits.
pub const MAX_ASSET_ID_BYTES: usize = 160;

const fn is_grammar_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/')
}

/// Whether `id` satisfies the corpus asset id grammar.
#[must_use]
pub fn is_valid_asset_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ASSET_ID_BYTES && id.bytes().all(is_grammar_byte)
}

fn prefix(kind: &str) -> String {
    format!("{kind}/")
}

/// The kind whose qualifier `asset_id` carries, if any.
#[must_use]
pub fn qualifier_of(asset_id: &str) -> Option<&'static str> {
    KINDS.iter().map(|(kind, _)| *kind).find(|kind| {
        asset_id
            .strip_prefix(*kind)
            .is_some_and(|r| r.starts_with('/'))
    })
}

/// The qualified asset id of `runtime_id` for `kind`. It may exceed the
/// grammar's length bound; check with [`is_valid_asset_id`].
#[must_use]
pub fn qualified_asset_id(kind: &str, runtime_id: &str) -> String {
    let mut out = prefix(kind);
    for b in runtime_id.bytes() {
        match b {
            b'.' => out.push_str(".."),
            b if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/') => {
                out.push(char::from(b));
            }
            b => out.push_str(&format!(".{b:02x}")),
        }
    }
    out
}

/// The plain asset id of `runtime_id`: itself, when the grammar admits it and
/// it does not read as a qualified id.
#[must_use]
pub fn plain_asset_id(runtime_id: &str) -> Option<&str> {
    (is_valid_asset_id(runtime_id) && qualifier_of(runtime_id).is_none()).then_some(runtime_id)
}

/// The asset id `runtime_id` of `kind` is released under when nothing else
/// holds its plain form: plain when representable, otherwise qualified.
/// `None` when even the qualified form exceeds the grammar.
#[must_use]
pub fn canonical_asset_id(kind: &str, runtime_id: &str) -> Option<String> {
    let id = plain_asset_id(runtime_id)
        .map_or_else(|| qualified_asset_id(kind, runtime_id), str::to_owned);
    is_valid_asset_id(&id).then_some(id)
}

fn decode(escaped: &str) -> Option<String> {
    let bytes = escaped.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(bytes.len()), 0);
    while i < bytes.len() {
        if bytes[i] != b'.' {
            out.push(bytes[i]);
            i += 1;
        } else if bytes.get(i + 1) == Some(&b'.') {
            out.push(b'.');
            i += 2;
        } else {
            let hex = escaped.get(i + 1..i + 3)?;
            if !hex
                .bytes()
                .all(|h| h.is_ascii_digit() || (b'a'..=b'f').contains(&h))
            {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        }
    }
    String::from_utf8(out).ok()
}

/// The runtime id the asset `asset_id` of `kind` stands for: the id itself,
/// or the decoded remainder of a qualified id. A malformed qualified id is
/// returned unchanged, so it can never equal the identity a payload declares.
#[must_use]
pub fn runtime_id<'a>(kind: &str, asset_id: &'a str) -> Cow<'a, str> {
    asset_id
        .strip_prefix(&prefix(kind))
        .and_then(decode)
        .map_or(Cow::Borrowed(asset_id), Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIND: &str = "assembly_type.v1";

    #[test]
    fn plain_ids_are_untouched_and_qualified_ids_round_trip() {
        for id in ["wall_assembly", "a.b-c/d_e", "x", "a..b", "a.3a"] {
            assert_eq!(canonical_asset_id(KIND, id).as_deref(), Some(id));
            assert_eq!(runtime_id(KIND, id), id);
        }
        for id in ["se:boverket:6:5", "a.b:c", "å", "x y", "a:", "a..3a:"] {
            let qualified = canonical_asset_id("corpus_passage.v1", id).unwrap();
            assert!(is_valid_asset_id(&qualified), "{qualified}");
            assert!(qualified.starts_with("corpus_passage.v1/"));
            assert_eq!(runtime_id("corpus_passage.v1", &qualified), id, "{id}");
        }
    }

    #[test]
    fn qualification_is_injective_and_never_collides_with_a_neighbour() {
        let ids = [
            "a:", "a.3a", "a..3a", "a", "a.", "a..", ".", ":", "..", "a:b", "a.3ab",
        ];
        let encoded: Vec<_> = ids.iter().map(|id| qualified_asset_id(KIND, id)).collect();
        for (i, a) in encoded.iter().enumerate() {
            for (j, b) in encoded.iter().enumerate() {
                assert_eq!(i == j, a == b, "{} vs {}", ids[i], ids[j]);
            }
        }
    }

    #[test]
    fn same_runtime_id_in_two_kinds_gets_two_asset_ids() {
        let a = qualified_asset_id("element_class.v1", "wall_assembly");
        let b = qualified_asset_id("assembly_type.v1", "wall_assembly");
        assert_ne!(a, b);
        assert_eq!(runtime_id("assembly_type.v1", &b), "wall_assembly");
        // A qualifier is only honoured for its own kind.
        assert_eq!(runtime_id("element_class.v1", &b), b);
    }

    #[test]
    fn ids_that_read_as_qualified_are_never_plain() {
        let lookalike = "assembly_type.v1/x";
        assert_eq!(plain_asset_id(lookalike), None);
        let id = canonical_asset_id("assembly_type.v1", lookalike).unwrap();
        assert_eq!(runtime_id("assembly_type.v1", &id), lookalike);
        assert_eq!(qualifier_of(&id), Some("assembly_type.v1"));
    }

    #[test]
    fn malformed_or_oversize_qualified_ids_do_not_resolve() {
        assert_eq!(
            runtime_id(KIND, "assembly_type.v1/a.zz"),
            "assembly_type.v1/a.zz"
        );
        assert_eq!(
            runtime_id(KIND, "assembly_type.v1/a."),
            "assembly_type.v1/a."
        );
        assert_eq!(
            runtime_id(KIND, "assembly_type.v1/a.3A"),
            "assembly_type.v1/a.3A"
        );
        assert_eq!(canonical_asset_id(KIND, &":".repeat(60)), None);
        assert!(!is_valid_asset_id(""));
        assert!(!is_valid_asset_id("a:b"));
    }
}
