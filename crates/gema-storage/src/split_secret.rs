//! Stores secrets that are too long for one Windows Credential Manager entry.
//!
//! A long value is split over entries named `<key>#<generation>#<index>`. The entry
//! `<key>` then holds a marker that names the generation, so writing it last switches
//! from the old value to the new one in a single step.

use gema_core::GemaError;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Most UTF-16 units in one entry: 2560 bytes.
pub(crate) const MAX_UNITS: usize = 1280;
/// Most parts of one secret.
pub(crate) const MAX_PARTS: usize = 64;

const MARKER: &str = "gema-split:";
const VERSION: &str = "v1";

/// Entries that each hold at most [`MAX_UNITS`].
pub(crate) trait RawEntries {
    fn set(&self, name: &str, value: &str) -> Result<(), GemaError>;
    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>, GemaError>;
    /// Succeeds when there is no such entry.
    fn delete(&self, name: &str) -> Result<(), GemaError>;
}

struct Marker {
    generation: String,
    count: usize,
    sha256: String,
}

impl Marker {
    fn parse(text: &str) -> Option<Self> {
        let mut fields = text.strip_prefix(MARKER)?.split(':');
        let marker = match (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        ) {
            (VERSION, generation, count, sha256) => Self {
                generation: generation.to_string(),
                count: count.parse().ok()?,
                sha256: sha256.to_string(),
            },
            _ => return None,
        };
        (fields.next().is_none() && (1..=MAX_PARTS).contains(&marker.count)).then_some(marker)
    }

    fn text(&self) -> String {
        let Self {
            generation,
            count,
            sha256,
        } = self;
        format!("{MARKER}{VERSION}:{generation}:{count}:{sha256}")
    }

    fn part_names<'a>(&'a self, key: &'a str) -> impl Iterator<Item = String> + 'a {
        (0..self.count).map(move |index| format!("{key}#{}#{index}", self.generation))
    }

    fn delete_parts(&self, raw: &dyn RawEntries, key: &str) -> Result<(), GemaError> {
        self.part_names(key).try_for_each(|name| raw.delete(&name))
    }
}

fn damaged() -> GemaError {
    GemaError::SecretsUnavailable("a stored secret is incomplete; save it again".to_string())
}

fn hash(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Cuts `value` between characters into pieces that fit one entry.
fn pieces(value: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let (mut start, mut units) = (0, 0);
    for (index, ch) in value.char_indices() {
        if units + ch.len_utf16() > MAX_UNITS {
            pieces.push(&value[start..index]);
            (start, units) = (index, 0);
        }
        units += ch.len_utf16();
    }
    pieces.push(&value[start..]);
    pieces
}

pub(crate) fn set_split(raw: &dyn RawEntries, key: &str, value: &str) -> Result<(), GemaError> {
    let pieces = pieces(value);
    if pieces.len() > MAX_PARTS {
        return Err(GemaError::Validation(
            "This secret is too long to store".to_string(),
        ));
    }
    let old = raw.get(key)?.and_then(|text| Marker::parse(&text));

    if pieces.len() == 1 && !value.starts_with(MARKER) {
        raw.set(key, value)?;
    } else {
        let marker = Marker {
            generation: uuid::Uuid::new_v4().simple().to_string(),
            count: pieces.len(),
            sha256: hash(value),
        };
        let written = marker
            .part_names(key)
            .zip(&pieces)
            .try_for_each(|(name, piece)| raw.set(&name, piece))
            .and_then(|()| raw.set(key, &marker.text()));
        if let Err(err) = written {
            let _ = marker.delete_parts(raw, key);
            return Err(err);
        }
    }

    // The new value is in place, so a leftover part is not a failed save.
    if let Some(Err(err)) = old.map(|old| old.delete_parts(raw, key)) {
        tracing::warn!(error = %err, "could not remove the parts of a replaced secret");
    }
    Ok(())
}

pub(crate) fn get_split(
    raw: &dyn RawEntries,
    key: &str,
) -> Result<Option<Zeroizing<String>>, GemaError> {
    let Some(text) = raw.get(key)? else {
        return Ok(None);
    };
    if !text.starts_with(MARKER) {
        return Ok(Some(text));
    }
    let marker = Marker::parse(&text).ok_or_else(damaged)?;
    // Reserved up front: growing would leave copies behind in freed memory.
    let mut value = Zeroizing::new(String::with_capacity(marker.count * MAX_UNITS * 3));
    for name in marker.part_names(key) {
        value.push_str(&raw.get(&name)?.ok_or_else(damaged)?);
    }
    if hash(&value) != marker.sha256 {
        return Err(damaged());
    }
    Ok(Some(value))
}

pub(crate) fn delete_split(raw: &dyn RawEntries, key: &str) -> Result<(), GemaError> {
    if let Some(marker) = raw.get(key)?.and_then(|text| Marker::parse(&text)) {
        marker.delete_parts(raw, key)?;
    }
    raw.delete(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// Behaves like Credential Manager: refuses long values. The call numbered
    /// `fail_at` (counting writes and deletes) fails.
    #[derive(Default)]
    struct Fake {
        entries: RefCell<BTreeMap<String, String>>,
        calls: Cell<usize>,
        fail_at: Cell<Option<usize>>,
    }

    impl Fake {
        fn holding(value: &str) -> Self {
            let fake = Self::default();
            set_split(&fake, "k", value).unwrap();
            fake.calls.set(0);
            fake
        }

        fn call(&self) -> Result<(), GemaError> {
            let call = self.calls.get();
            self.calls.set(call + 1);
            if self.fail_at.get() == Some(call) {
                return Err(GemaError::SecretsUnavailable("locked".to_string()));
            }
            Ok(())
        }

        fn names(&self) -> Vec<String> {
            self.entries.borrow().keys().cloned().collect()
        }

        fn value(&self) -> String {
            get_split(self, "k").unwrap().unwrap().to_string()
        }
    }

    impl RawEntries for Fake {
        fn set(&self, name: &str, value: &str) -> Result<(), GemaError> {
            self.call()?;
            assert!(value.encode_utf16().count() <= MAX_UNITS, "too long");
            self.entries
                .borrow_mut()
                .insert(name.to_string(), value.to_string());
            Ok(())
        }

        fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
            Ok(self.entries.borrow().get(name).cloned().map(Zeroizing::new))
        }

        fn delete(&self, name: &str) -> Result<(), GemaError> {
            self.call()?;
            self.entries.borrow_mut().remove(name);
            Ok(())
        }
    }

    #[test]
    fn short_values_use_one_entry() {
        let value = "x".repeat(MAX_UNITS);
        let fake = Fake::holding(&value);
        assert_eq!(fake.names(), ["k"]);
        assert_eq!(fake.entries.borrow()["k"], value);
        assert_eq!(fake.value(), value);
    }

    #[test]
    fn long_values_round_trip() {
        for value in [
            "x".repeat(MAX_UNITS + 1),
            "0123456789".repeat(337)[..3369].to_string(),
            "🔑".repeat(2000),
            format!("x{}", "🔑é".repeat(1000)),
        ] {
            let fake = Fake::holding(&value);
            assert!(fake.names().len() > 2);
            assert_eq!(fake.value(), value);
        }
        assert!(get_split(&Fake::default(), "k").unwrap().is_none());
    }

    #[test]
    fn interrupted_write_keeps_the_old_value() {
        for (old, new) in [
            ("old".to_string(), "n".repeat(3000)),
            ("o".repeat(3000), "n".repeat(4000)),
            ("o".repeat(3000), "new".to_string()),
        ] {
            let mut fail_at = 0;
            loop {
                let fake = Fake::holding(&old);
                fake.fail_at.set(Some(fail_at));
                if set_split(&fake, "k", &new).is_ok() {
                    assert_eq!(fake.value(), new);
                    break;
                }
                assert_eq!(fake.value(), old, "failed at call {fail_at}");
                fail_at += 1;
            }
        }
    }

    #[test]
    fn replacing_removes_old_parts() {
        let fake = Fake::holding(&"o".repeat(3000));
        let old = fake.names();
        set_split(&fake, "k", &"n".repeat(3000)).unwrap();
        assert_eq!(fake.names().len(), 4);
        assert!(fake.names().iter().all(|n| n == "k" || !old.contains(n)));
        set_split(&fake, "k", "short").unwrap();
        assert_eq!(fake.names(), ["k"]);
    }

    #[test]
    fn damage_is_an_error() {
        let long = "x".repeat(3000);
        let missing = Fake::holding(&long);
        let part = missing.names().pop().unwrap();
        missing.entries.borrow_mut().remove(&part);
        assert!(get_split(&missing, "k").is_err());

        let changed = Fake::holding(&long);
        let part = changed.names().pop().unwrap();
        changed.entries.borrow_mut().insert(part, "y".to_string());
        assert!(get_split(&changed, "k").is_err());

        for marker in [
            "gema-split:v2:a:1:b",
            "gema-split:",
            "gema-split:v1:a:999:b",
        ] {
            let unknown = Fake::default();
            unknown.set("k", marker).unwrap();
            assert!(get_split(&unknown, "k").is_err(), "{marker}");
            // It can still be replaced.
            set_split(&unknown, "k", "new").unwrap();
            assert_eq!(unknown.value(), "new");
        }
    }

    #[test]
    fn delete_can_be_repeated() {
        let mut fail_at = 0;
        loop {
            let fake = Fake::holding(&"x".repeat(3000));
            fake.fail_at.set(Some(fail_at));
            let done = delete_split(&fake, "k").is_ok();
            fake.fail_at.set(None);
            delete_split(&fake, "k").unwrap();
            assert!(fake.names().is_empty(), "failed at call {fail_at}");
            if done {
                break;
            }
            fail_at += 1;
        }
    }

    #[test]
    fn marker_lookalikes_are_values() {
        let fake = Fake::holding("gema-split:v1:x:1:y");
        assert_eq!(fake.value(), "gema-split:v1:x:1:y");
        delete_split(&fake, "k").unwrap();
        assert!(fake.names().is_empty());
    }

    #[test]
    fn too_long_is_refused() {
        let fake = Fake::default();
        set_split(&fake, "k", &"x".repeat(MAX_UNITS * MAX_PARTS)).unwrap();
        let err = set_split(&fake, "other", &"x".repeat(MAX_UNITS * MAX_PARTS + 1)).unwrap_err();
        assert!(matches!(err, GemaError::Validation(_)));
        assert!(fake.names().iter().all(|n| !n.starts_with("other")));
    }
}
