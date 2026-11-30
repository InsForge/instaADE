//! The app's saved settings, `settings.json` in the app config dir. It holds the sandboxes
//! whose GitHub sign-in the user put off with Later, so the offer does not come back after a
//! restart: `{"githubLater": {"<sandbox id>": <instabox user id>}}`. Each entry belongs to the
//! user who clicked Later, so another user signed in on this computer neither sees nor drops it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::gate::{Gate, guarded};

const GITHUB_LATER: &str = "githubLater";

/// Every write goes through the caller's gate, right when it happens: a change of a flow whose
/// account has changed since is not written, and that is not an error.
pub trait SettingsStore: Send + Sync {
    /// Keeps that `user` put off the GitHub sign-in on sandbox `id`.
    fn add_github_later(&self, user: i64, id: &str, gate: &dyn Gate) -> Result<(), String>;
    /// Drops the entries of `user` whose sandbox `listed` (the whole machine list) does not
    /// have, and returns the rest of `user`'s.
    fn prune_github_later(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<String>, String>;
}

/// `settings.json`. Keys this build does not know are kept as they are.
pub struct FileSettings {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileSettings {
    pub fn new(path: PathBuf) -> Self {
        FileSettings {
            path,
            lock: Mutex::new(()),
        }
    }

    /// The file's object. A missing or empty file is an empty one. Any other read problem, or
    /// text that is not a JSON object, is an error, so a caller never writes over a file it
    /// could not understand.
    fn read(&self) -> Result<Map<String, Value>, String> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(e) => return Err(self.unreadable(&e.to_string())),
        };
        if text.trim().is_empty() {
            return Ok(Map::new());
        }
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Err(self.unreadable("not a JSON object")),
            Err(e) => Err(self.unreadable(&e.to_string())),
        }
    }

    fn unreadable(&self, reason: &str) -> String {
        format!(
            "Could not read the settings ({}): {reason}. They were left unchanged.",
            self.path.display()
        )
    }

    /// Writes a temp file, then renames it over the real one.
    fn write(&self, map: &Map<String, Value>) -> Result<(), String> {
        let json = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }

    /// Reads, lets `f` change the Later entries (sandbox id to user id), and writes through
    /// `gate` when `f` changed them. Returns what `f` returns.
    fn change<R>(
        &self,
        gate: &dyn Gate,
        f: impl FnOnce(&mut Map<String, Value>) -> (bool, R),
    ) -> Result<R, String> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read()?;
        let mut later = match map.remove(GITHUB_LATER) {
            Some(Value::Object(m)) => m,
            // Another shape from a newer build is not ours to fix: leave the file alone.
            Some(_) => return Err(self.unreadable("githubLater is not an object")),
            None => Map::new(),
        };
        let (changed, out) = f(&mut later);
        if changed {
            if !later.is_empty() {
                map.insert(GITHUB_LATER.into(), Value::Object(later));
            }
            guarded(gate, || self.write(&map)).unwrap_or(Ok(()))?;
        }
        Ok(out)
    }
}

impl SettingsStore for FileSettings {
    fn add_github_later(&self, user: i64, id: &str, gate: &dyn Gate) -> Result<(), String> {
        self.change(gate, |later| {
            let changed = later.get(id) != Some(&Value::from(user));
            later.insert(id.to_string(), Value::from(user));
            (changed, ())
        })
    }

    fn prune_github_later(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<String>, String> {
        self.change(gate, |later| {
            let before = later.len();
            let mine = |v: &Value| v.as_i64() == Some(user);
            later.retain(|id, v| !mine(v) || listed.contains(id));
            let kept = later
                .iter()
                .filter(|(_, v)| mine(v))
                .map(|(id, _)| id.clone())
                .collect();
            (later.len() != before, kept)
        })
    }
}

/// Settings in memory, for tests.
#[derive(Default)]
pub struct MemorySettings(Mutex<std::collections::HashMap<String, i64>>);

impl SettingsStore for MemorySettings {
    fn add_github_later(&self, user: i64, id: &str, gate: &dyn Gate) -> Result<(), String> {
        guarded(gate, || {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.to_string(), user);
        });
        Ok(())
    }

    fn prune_github_later(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<String>, String> {
        let mut later = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guarded(gate, || {
            later.retain(|id, u| *u != user || listed.contains(id));
        });
        Ok(later
            .iter()
            .filter(|(_, u)| **u == user)
            .map(|(id, _)| id.clone())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Open;

    struct Closed;
    impl Gate for Closed {
        fn run(&self, _: &mut dyn FnMut()) -> bool {
            false
        }
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cfg").join("settings.json");
        (dir, path)
    }

    #[test]
    fn later_survives_a_new_store_and_belongs_to_its_user() {
        let (_d, path) = file();
        let store = FileSettings::new(path.clone());
        store.add_github_later(7, "m1", &Open).unwrap();
        store.add_github_later(8, "m2", &Open).unwrap();
        let again = FileSettings::new(path.clone());
        let all = set(&["m1", "m2"]);
        assert_eq!(
            again.prune_github_later(7, &all, &Open).unwrap(),
            set(&["m1"])
        );
        assert_eq!(
            again.prune_github_later(8, &all, &Open).unwrap(),
            set(&["m2"])
        );
        let json: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({"githubLater": {"m1": 7, "m2": 8}}));
    }

    #[test]
    fn prune_drops_only_the_users_gone_sandboxes() {
        let (_d, path) = file();
        let store = FileSettings::new(path.clone());
        store.add_github_later(7, "gone", &Open).unwrap();
        store.add_github_later(7, "kept", &Open).unwrap();
        // Another user's sandbox is not in user 7's list, and stays.
        store.add_github_later(8, "theirs", &Open).unwrap();
        assert_eq!(
            store.prune_github_later(7, &set(&["kept"]), &Open).unwrap(),
            set(&["kept"])
        );
        let json: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"githubLater": {"kept": 7, "theirs": 8}})
        );
    }

    #[test]
    fn other_keys_are_kept() {
        let (_d, path) = file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"future": [1, 2]}"#).unwrap();
        FileSettings::new(path.clone())
            .add_github_later(7, "m1", &Open)
            .unwrap();
        let json: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"future": [1, 2], "githubLater": {"m1": 7}})
        );
    }

    #[test]
    fn an_unreadable_file_is_never_written_over() {
        let (_d, path) = file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in ["not json", "[1]", r#"{"githubLater": [1]}"#] {
            std::fs::write(&path, text).unwrap();
            let store = FileSettings::new(path.clone());
            let err = store.add_github_later(7, "m1", &Open).unwrap_err();
            assert!(err.contains("left unchanged"), "{err}");
            assert!(store.prune_github_later(7, &set(&[]), &Open).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn a_missing_file_is_empty_and_a_prune_with_nothing_to_drop_writes_nothing() {
        let (_d, path) = file();
        let store = FileSettings::new(path.clone());
        assert!(
            store
                .prune_github_later(7, &set(&["m1"]), &Open)
                .unwrap()
                .is_empty()
        );
        assert!(!path.exists());
    }

    #[test]
    fn a_closed_gate_writes_nothing() {
        let (_d, path) = file();
        let store = FileSettings::new(path.clone());
        store.add_github_later(7, "m1", &Closed).unwrap();
        assert!(!path.exists());
        store.add_github_later(7, "m1", &Open).unwrap();
        store.prune_github_later(7, &set(&[]), &Closed).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("m1"));
    }

    #[test]
    fn memory_settings_follow_the_same_rules() {
        let store = MemorySettings::default();
        store.add_github_later(7, "gone", &Open).unwrap();
        store.add_github_later(7, "kept", &Open).unwrap();
        store.add_github_later(8, "theirs", &Open).unwrap();
        assert_eq!(
            store.prune_github_later(7, &set(&["kept"]), &Open).unwrap(),
            set(&["kept"])
        );
        assert_eq!(
            store
                .prune_github_later(8, &set(&["theirs"]), &Open)
                .unwrap(),
            set(&["theirs"])
        );
    }
}
