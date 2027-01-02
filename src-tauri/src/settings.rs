//! The app's saved settings, `settings.json` in the app config dir. For each instabox user it
//! holds:
//! - the sandboxes whose GitHub sign-in the user put off with Later, so the offer does not come
//!   back after a restart: `{"githubLater": {"<user id>": ["<sandbox id>", ...]}}`;
//! - the next steps of an SSH host ADE (Orca, Paseo) the user clicked Done on, so an Open does
//!   not show them again after a restart: `{"stepsDone": {"<user id>": {"<ADE id>":
//!   ["<sandbox id>", ...]}}}`. The ADE's app keeps the host the user added there.
//!
//! Each user's entries stand on their own: another user signed in on this computer neither sees
//! nor drops them, also for a sandbox they share in a workspace.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::ade::Ade;
use crate::gate::{Gate, guarded};
use crate::t3proxy::Gate as ProxyMode;

const GITHUB_LATER: &str = "githubLater";
const STEPS_DONE: &str = "stepsDone";

/// Every write goes through the caller's gate, right when it happens: a change of a flow whose
/// account has changed since is not written, and that is not an error.
pub trait SettingsStore: Send + Sync {
    fn proxy_mode(&self, user: i64, org: &str) -> Result<ProxyMode, String>;
    fn set_proxy_mode(
        &self,
        user: i64,
        org: &str,
        mode: ProxyMode,
        gate: &dyn Gate,
    ) -> Result<(), String>;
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
    /// Keeps that `user` clicked Done on the next step in `ade` on sandbox `id`.
    fn add_step_done(&self, user: i64, id: &str, ade: Ade, gate: &dyn Gate) -> Result<(), String>;
    /// Forgets that `user` clicked Done on the next step in `ade` on sandbox `id`: an Install or
    /// Reconnect showed it again.
    fn remove_step_done(
        &self,
        user: i64,
        id: &str,
        ade: Ade,
        gate: &dyn Gate,
    ) -> Result<(), String>;
    /// Drops the Dones of `user` whose sandbox `listed` (the whole machine list) does not have,
    /// and returns the rest of `user`'s, in the ADEs this build knows.
    fn prune_steps_done(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<(String, Ade)>, String>;
}

/// The sandboxes each user put off, by user id.
type Later = BTreeMap<String, BTreeSet<String>>;

/// The sandboxes whose next step each user clicked Done on, by user id, then ADE id. An ADE id
/// this build does not know is kept as it is.
type Done = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

/// `githubLater` as written now, `{"<user id>": ["<sandbox id>", ...]}`, or as the first
/// builds wrote it, `{"<sandbox id>": <user id>}`, which kept one user per sandbox. The flag
/// says the first shape was read, so it is written back in the new one. Anything else is an
/// error, with the reason.
fn parse_later(value: Option<Value>) -> Result<(Later, bool), &'static str> {
    let mut later = Later::new();
    let mut old = false;
    let entries = match value {
        None => return Ok((later, old)),
        Some(Value::Object(m)) => m,
        Some(_) => return Err("githubLater is not an object"),
    };
    for (key, v) in entries {
        match v {
            Value::Array(ids) => {
                let set = later.entry(key).or_default();
                for id in ids {
                    let id = id
                        .as_str()
                        .ok_or("githubLater holds a sandbox id that is not text")?;
                    set.insert(id.to_string());
                }
            }
            Value::Number(n) => {
                let user = n
                    .as_i64()
                    .ok_or("githubLater holds a user id that is not a number")?;
                later.entry(user.to_string()).or_default().insert(key);
                old = true;
            }
            _ => return Err("githubLater holds an entry of another shape"),
        }
    }
    Ok((later, old))
}

fn later_value(later: &Later) -> Value {
    Value::Object(
        later
            .iter()
            .map(|(user, ids)| {
                (
                    user.clone(),
                    Value::from(ids.iter().cloned().collect::<Vec<_>>()),
                )
            })
            .collect(),
    )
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

    /// Reads, lets `f` change the file's object, and writes it through `gate` when `f` says
    /// so. Returns what `f` returns.
    fn edit<R>(
        &self,
        gate: &dyn Gate,
        f: impl FnOnce(&mut Map<String, Value>) -> Result<(bool, R), String>,
    ) -> Result<R, String> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read()?;
        let (write, out) = f(&mut map)?;
        if write {
            guarded(gate, || self.write(&map)).unwrap_or(Ok(()))?;
        }
        Ok(out)
    }

    /// Reads, lets `f` change the Later entries, and writes through `gate` when `f` changed
    /// them or the file had the first shape. Returns what `f` returns.
    fn change<R>(
        &self,
        gate: &dyn Gate,
        f: impl FnOnce(&mut Later) -> (bool, R),
    ) -> Result<R, String> {
        self.edit(gate, |map| {
            // A shape from a newer build is not ours to fix: leave the file alone.
            let (mut later, old) =
                parse_later(map.remove(GITHUB_LATER)).map_err(|r| self.unreadable(r))?;
            let (changed, out) = f(&mut later);
            later.retain(|_, ids| !ids.is_empty());
            if !later.is_empty() {
                map.insert(GITHUB_LATER.into(), later_value(&later));
            }
            Ok((changed || old, out))
        })
    }

    /// Reads, lets `f` change the Done entries, and writes through `gate` when `f` changed
    /// them. Returns what `f` returns.
    fn change_done<R>(
        &self,
        gate: &dyn Gate,
        f: impl FnOnce(&mut Done) -> (bool, R),
    ) -> Result<R, String> {
        self.edit(gate, |map| {
            // A shape from a newer build is not ours to fix: leave the file alone.
            let mut done: Done = match map.remove(STEPS_DONE) {
                None => Done::new(),
                Some(v) => serde_json::from_value(v)
                    .map_err(|e| self.unreadable(&format!("stepsDone: {e}")))?,
            };
            let (changed, out) = f(&mut done);
            for ades in done.values_mut() {
                ades.retain(|_, ids| !ids.is_empty());
            }
            done.retain(|_, ades| !ades.is_empty());
            if !done.is_empty() {
                let value = serde_json::to_value(&done).map_err(|e| e.to_string())?;
                map.insert(STEPS_DONE.into(), value);
            }
            Ok((changed, out))
        })
    }
}

impl SettingsStore for FileSettings {
    fn proxy_mode(&self, user: i64, org: &str) -> Result<ProxyMode, String> {
        let _lock = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let map = self.read()?;
        let mut entries = &map;
        for key in ["t3", "proxyMode", &user.to_string()] {
            let Some(value) = entries.get(key) else {
                return Ok(ProxyMode::Tested);
            };
            entries = value
                .as_object()
                .ok_or_else(|| self.unreadable("invalid T3 proxy settings"))?;
        }
        entries.get(org).map_or(Ok(ProxyMode::Tested), |value| {
            serde_json::from_value(value.clone())
                .map_err(|_| self.unreadable("invalid T3 proxy mode"))
        })
    }

    fn set_proxy_mode(
        &self,
        user: i64,
        org: &str,
        mode: ProxyMode,
        gate: &dyn Gate,
    ) -> Result<(), String> {
        self.edit(gate, |map| {
            let mut entries = map;
            for key in ["t3", "proxyMode", &user.to_string()] {
                entries = entries
                    .entry(key)
                    .or_insert_with(|| Value::Object(Map::new()))
                    .as_object_mut()
                    .ok_or_else(|| self.unreadable("invalid T3 proxy settings"))?;
            }
            entries.insert(org.into(), serde_json::json!(mode));
            Ok((true, ()))
        })
    }

    fn add_github_later(&self, user: i64, id: &str, gate: &dyn Gate) -> Result<(), String> {
        self.change(gate, |later| {
            let added = later
                .entry(user.to_string())
                .or_default()
                .insert(id.to_string());
            (added, ())
        })
    }

    fn prune_github_later(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<String>, String> {
        self.change(gate, |later| {
            let mine = later.entry(user.to_string()).or_default();
            let before = mine.len();
            mine.retain(|id| listed.contains(id));
            let kept = mine.iter().cloned().collect();
            (mine.len() != before, kept)
        })
    }

    fn add_step_done(&self, user: i64, id: &str, ade: Ade, gate: &dyn Gate) -> Result<(), String> {
        self.change_done(gate, |done| {
            let added = done
                .entry(user.to_string())
                .or_default()
                .entry(ade.id().to_string())
                .or_default()
                .insert(id.to_string());
            (added, ())
        })
    }

    fn remove_step_done(
        &self,
        user: i64,
        id: &str,
        ade: Ade,
        gate: &dyn Gate,
    ) -> Result<(), String> {
        self.change_done(gate, |done| {
            let removed = done
                .get_mut(&user.to_string())
                .and_then(|ades| ades.get_mut(ade.id()))
                .is_some_and(|ids| ids.remove(id));
            (removed, ())
        })
    }

    fn prune_steps_done(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<(String, Ade)>, String> {
        self.change_done(gate, |done| {
            let mut changed = false;
            let mut kept = HashSet::new();
            for (ade, ids) in done.entry(user.to_string()).or_default() {
                let before = ids.len();
                ids.retain(|id| listed.contains(id));
                changed |= ids.len() != before;
                if let Some(ade) = Ade::from_id(ade) {
                    kept.extend(ids.iter().map(|id| (id.clone(), ade)));
                }
            }
            (changed, kept)
        })
    }
}

/// Settings in memory, for tests: the (user, sandbox) pairs of Later, and the (user, sandbox,
/// ADE) triples of Done.
#[derive(Default)]
pub struct MemorySettings {
    proxy: Mutex<BTreeMap<(i64, String), ProxyMode>>,
    later: Mutex<HashSet<(i64, String)>>,
    done: Mutex<HashSet<(i64, String, Ade)>>,
}

impl SettingsStore for MemorySettings {
    fn proxy_mode(&self, user: i64, org: &str) -> Result<ProxyMode, String> {
        Ok(self
            .proxy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(user, org.into()))
            .copied()
            .unwrap_or(ProxyMode::Tested))
    }

    fn set_proxy_mode(
        &self,
        user: i64,
        org: &str,
        mode: ProxyMode,
        gate: &dyn Gate,
    ) -> Result<(), String> {
        guarded(gate, || {
            self.proxy
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((user, org.into()), mode);
        });
        Ok(())
    }

    fn add_github_later(&self, user: i64, id: &str, gate: &dyn Gate) -> Result<(), String> {
        guarded(gate, || {
            self.later
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((user, id.to_string()));
        });
        Ok(())
    }

    fn prune_github_later(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<String>, String> {
        let mut later = self.later.lock().unwrap_or_else(|e| e.into_inner());
        guarded(gate, || {
            later.retain(|(u, id)| *u != user || listed.contains(id));
        });
        Ok(later
            .iter()
            .filter(|(u, _)| *u == user)
            .map(|(_, id)| id.clone())
            .collect())
    }

    fn add_step_done(&self, user: i64, id: &str, ade: Ade, gate: &dyn Gate) -> Result<(), String> {
        guarded(gate, || {
            self.done
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((user, id.to_string(), ade));
        });
        Ok(())
    }

    fn remove_step_done(
        &self,
        user: i64,
        id: &str,
        ade: Ade,
        gate: &dyn Gate,
    ) -> Result<(), String> {
        guarded(gate, || {
            self.done
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(user, id.to_string(), ade));
        });
        Ok(())
    }

    fn prune_steps_done(
        &self,
        user: i64,
        listed: &HashSet<String>,
        gate: &dyn Gate,
    ) -> Result<HashSet<(String, Ade)>, String> {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        guarded(gate, || {
            done.retain(|(u, id, _)| *u != user || listed.contains(id));
        });
        Ok(done
            .iter()
            .filter(|(u, ..)| *u == user)
            .map(|(_, id, ade)| (id.clone(), *ade))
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

    fn saved(path: &PathBuf) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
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
        assert_eq!(
            saved(&path),
            serde_json::json!({"githubLater": {"7": ["m1"], "8": ["m2"]}})
        );
    }

    /// Two users of one workspace put off the same sandbox: each one's Later stands, and one
    /// losing the sandbox from their list drops only theirs.
    #[test]
    fn two_users_put_off_the_same_sandbox_each_for_themselves() {
        let (_d, path) = file();
        let store = FileSettings::new(path.clone());
        store.add_github_later(7, "shared", &Open).unwrap();
        store.add_github_later(8, "shared", &Open).unwrap();
        let again = FileSettings::new(path.clone());
        let listed = set(&["shared"]);
        assert_eq!(
            again.prune_github_later(7, &listed, &Open).unwrap(),
            set(&["shared"])
        );
        assert_eq!(
            again.prune_github_later(8, &listed, &Open).unwrap(),
            set(&["shared"])
        );
        assert_eq!(
            saved(&path),
            serde_json::json!({"githubLater": {"7": ["shared"], "8": ["shared"]}})
        );
        // User 8 left the workspace: their list no longer has it.
        assert!(
            again
                .prune_github_later(8, &set(&[]), &Open)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            again.prune_github_later(7, &listed, &Open).unwrap(),
            set(&["shared"])
        );
    }

    #[test]
    fn the_first_shape_is_read_and_written_back_in_the_new_one() {
        let (_d, path) = file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"future": 1, "githubLater": {"m1": 7, "m2": 8}}"#).unwrap();
        let store = FileSettings::new(path.clone());
        let all = set(&["m1", "m2"]);
        assert_eq!(
            store.prune_github_later(7, &all, &Open).unwrap(),
            set(&["m1"])
        );
        assert_eq!(
            saved(&path),
            serde_json::json!({"future": 1, "githubLater": {"7": ["m1"], "8": ["m2"]}})
        );
        // A second user's Later on m1 keeps the first one's.
        std::fs::write(&path, r#"{"githubLater": {"m1": 7}}"#).unwrap();
        store.add_github_later(8, "m1", &Open).unwrap();
        assert_eq!(
            saved(&path),
            serde_json::json!({"githubLater": {"7": ["m1"], "8": ["m1"]}})
        );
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
        assert_eq!(
            saved(&path),
            serde_json::json!({"githubLater": {"7": ["kept"], "8": ["theirs"]}})
        );
        // Once a user has none, their entry goes.
        store.prune_github_later(7, &set(&[]), &Open).unwrap();
        assert_eq!(
            saved(&path),
            serde_json::json!({"githubLater": {"8": ["theirs"]}})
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
        assert_eq!(
            saved(&path),
            serde_json::json!({"future": [1, 2], "githubLater": {"7": ["m1"]}})
        );
    }

    #[test]
    fn an_unreadable_file_is_never_written_over() {
        let (_d, path) = file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in [
            "not json",
            "[1]",
            r#"{"githubLater": [1]}"#,
            r#"{"githubLater": {"7": [1]}}"#,
            r#"{"githubLater": {"m1": "7"}}"#,
        ] {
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
    fn proxy_changes_are_scoped_and_only_committed_while_signed_in() {
        let (_dir, path) = file();
        let store = FileSettings::new(path.clone());
        store.add_github_later(7, "m1", &Open).unwrap();
        store
            .set_proxy_mode(7, "team", ProxyMode::Any, &Open)
            .unwrap();
        store
            .set_proxy_mode(8, "team", ProxyMode::Off, &Open)
            .unwrap();
        store
            .set_proxy_mode(7, "team", ProxyMode::Off, &Closed)
            .unwrap();
        let again = FileSettings::new(path.clone());
        assert_eq!(again.proxy_mode(7, "team").unwrap(), ProxyMode::Any);
        assert_eq!(again.proxy_mode(8, "team").unwrap(), ProxyMode::Off);
        assert_eq!(again.proxy_mode(7, "personal").unwrap(), ProxyMode::Tested);
        assert_eq!(saved(&path)["githubLater"]["7"], serde_json::json!(["m1"]));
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

    fn done(pairs: &[(&str, Ade)]) -> HashSet<(String, Ade)> {
        pairs
            .iter()
            .map(|(id, ade)| (id.to_string(), *ade))
            .collect()
    }

    #[test]
    fn done_survives_a_new_store_per_user_and_ade_next_to_later() {
        let (_d, path) = file();
        let store = FileSettings::new(path.clone());
        store.add_github_later(7, "m1", &Open).unwrap();
        store.add_step_done(7, "m1", Ade::Paseo, &Open).unwrap();
        store.add_step_done(7, "m2", Ade::Orca, &Open).unwrap();
        store.add_step_done(8, "m1", Ade::Paseo, &Open).unwrap();
        let again = FileSettings::new(path.clone());
        let all = set(&["m1", "m2"]);
        assert_eq!(
            again.prune_steps_done(7, &all, &Open).unwrap(),
            done(&[("m1", Ade::Paseo), ("m2", Ade::Orca)])
        );
        assert_eq!(
            again.prune_steps_done(8, &all, &Open).unwrap(),
            done(&[("m1", Ade::Paseo)])
        );
        assert_eq!(
            saved(&path),
            serde_json::json!({
                "githubLater": {"7": ["m1"]},
                "stepsDone": {"7": {"orca": ["m2"], "paseo": ["m1"]}, "8": {"paseo": ["m1"]}}
            })
        );
        // m1 is gone from user 7's list: only their Done on it goes, and Later keeps its own.
        assert_eq!(
            again.prune_steps_done(7, &set(&["m2"]), &Open).unwrap(),
            done(&[("m2", Ade::Orca)])
        );
        assert_eq!(
            saved(&path),
            serde_json::json!({
                "githubLater": {"7": ["m1"]},
                "stepsDone": {"7": {"orca": ["m2"]}, "8": {"paseo": ["m1"]}}
            })
        );
    }

    #[test]
    fn remove_drops_only_that_users_done_of_that_sandbox_and_ade() {
        let (_d, path) = file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"githubLater": {"7": ["m1"]}, "stepsDone": {"7": {"later-ade": ["m1"], "orca": ["m1"], "paseo": ["m1", "m2"]}, "8": {"paseo": ["m1"]}}}"#,
        )
        .unwrap();
        let store = FileSettings::new(path.clone());
        store.remove_step_done(7, "m1", Ade::Paseo, &Open).unwrap();
        assert_eq!(
            saved(&path),
            serde_json::json!({
                "githubLater": {"7": ["m1"]},
                "stepsDone": {
                    "7": {"later-ade": ["m1"], "orca": ["m1"], "paseo": ["m2"]},
                    "8": {"paseo": ["m1"]}
                }
            })
        );
        // The last one of a user goes with its ADE and user.
        store.remove_step_done(8, "m1", Ade::Paseo, &Open).unwrap();
        assert_eq!(
            saved(&path)["stepsDone"],
            serde_json::json!({"7": {"later-ade": ["m1"], "orca": ["m1"], "paseo": ["m2"]}})
        );
        // Nothing to remove, or a closed gate: the file stays as it is.
        let before = std::fs::read_to_string(&path).unwrap();
        store.remove_step_done(9, "m1", Ade::Paseo, &Open).unwrap();
        store.remove_step_done(7, "m3", Ade::Orca, &Open).unwrap();
        store.remove_step_done(7, "m1", Ade::Orca, &Closed).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // An unreadable value is never written over.
        let text = r#"{"stepsDone": {"7": ["m1"]}}"#;
        std::fs::write(&path, text).unwrap();
        let err = store
            .remove_step_done(7, "m1", Ade::Paseo, &Open)
            .unwrap_err();
        assert!(err.contains("left unchanged"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn done_of_an_unknown_ade_is_kept_and_an_unreadable_one_never_written_over() {
        let (_d, path) = file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A newer build's ADE: not returned, and kept while its sandbox is listed.
        std::fs::write(&path, r#"{"stepsDone": {"7": {"later-ade": ["m1"]}}}"#).unwrap();
        let store = FileSettings::new(path.clone());
        store.add_step_done(7, "m1", Ade::Paseo, &Open).unwrap();
        assert_eq!(
            store.prune_steps_done(7, &set(&["m1"]), &Open).unwrap(),
            done(&[("m1", Ade::Paseo)])
        );
        assert_eq!(
            saved(&path),
            serde_json::json!({"stepsDone": {"7": {"later-ade": ["m1"], "paseo": ["m1"]}}})
        );
        for text in [
            r#"{"stepsDone": [1]}"#,
            r#"{"stepsDone": {"7": ["m1"]}}"#,
            r#"{"stepsDone": {"7": {"paseo": [1]}}}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            let err = store.add_step_done(7, "m1", Ade::Paseo, &Open).unwrap_err();
            assert!(err.contains("left unchanged"), "{err}");
            assert!(store.prune_steps_done(7, &set(&[]), &Open).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn memory_settings_follow_the_same_rules() {
        let store = MemorySettings::default();
        store.add_github_later(7, "gone", &Open).unwrap();
        store.add_github_later(7, "kept", &Open).unwrap();
        store.add_github_later(8, "theirs", &Open).unwrap();
        store.add_github_later(8, "kept", &Open).unwrap();
        assert_eq!(
            store.prune_github_later(7, &set(&["kept"]), &Open).unwrap(),
            set(&["kept"])
        );
        assert_eq!(
            store
                .prune_github_later(8, &set(&["theirs", "kept"]), &Open)
                .unwrap(),
            set(&["theirs", "kept"])
        );
        store.add_step_done(7, "gone", Ade::Paseo, &Open).unwrap();
        store.add_step_done(7, "kept", Ade::Orca, &Open).unwrap();
        store.add_step_done(8, "gone", Ade::Paseo, &Open).unwrap();
        assert_eq!(
            store.prune_steps_done(7, &set(&["kept"]), &Open).unwrap(),
            done(&[("kept", Ade::Orca)])
        );
        assert_eq!(
            store.prune_steps_done(8, &set(&["gone"]), &Open).unwrap(),
            done(&[("gone", Ade::Paseo)])
        );
        store
            .remove_step_done(8, "gone", Ade::Paseo, &Open)
            .unwrap();
        store
            .remove_step_done(7, "kept", Ade::Orca, &Closed)
            .unwrap();
        assert!(
            store
                .prune_steps_done(8, &set(&["gone"]), &Open)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.prune_steps_done(7, &set(&["kept"]), &Open).unwrap(),
            done(&[("kept", Ade::Orca)])
        );
    }
}
