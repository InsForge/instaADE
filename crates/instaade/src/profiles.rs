use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn env_nonempty(key: &str) -> Option<OsString> {
    env::var_os(key).filter(|v| !v.is_empty())
}

pub fn validate_name(name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err(format!(
            "profile name '{name}' must be 1-64 characters long"
        ));
    }
    let first = bytes[0];
    if !(first.is_ascii_alphanumeric() || first == b'_') {
        return Err(format!(
            "profile name '{name}' must start with a letter, digit or '_'"
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(format!(
            "profile name '{name}' may only contain letters, digits, '-', '_' and '.'"
        ));
    }
    if name.ends_with('.')
        || matches!(
            name.to_ascii_lowercase().split('.').next(),
            Some("aux" | "con" | "nul" | "prn" | "com1" | "lpt1")
        )
    {
        return Err("reserved profile name".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ProfilesFile {
    version: u32,
    #[serde(default)]
    profiles: BTreeMap<String, ProfileMeta>,
}

#[derive(Clone)]
pub struct Store {
    pub base_dir: PathBuf,
    pub bin: OsString,
}

pub struct Whoami {
    pub user_id: Option<String>,
    pub email: Option<String>,
}

impl Store {
    pub fn from_env() -> Self {
        Self {
            base_dir: config_dir(),
            bin: env_nonempty("INSTAADE_INSTABOX_BIN")
                .unwrap_or_else(|| OsString::from("instabox")),
        }
    }

    pub fn has_default_login(&self) -> bool {
        env_nonempty("INSTABOX_API_KEY").is_some()
            || env_nonempty("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(
                        env_nonempty("HOME")
                            .or_else(|| env_nonempty("USERPROFILE"))
                            .unwrap_or_default(),
                    )
                    .join(".config")
                })
                .join("instabox/credentials.json")
                .is_file()
    }

    pub fn profiles_file(&self) -> PathBuf {
        self.base_dir.join("profiles.json")
    }

    pub fn xdg_home(&self, name: &str) -> PathBuf {
        self.base_dir.join("profiles").join(name)
    }

    pub fn read_profiles(&self) -> Result<BTreeMap<String, ProfileMeta>, String> {
        let path = self.profiles_file();
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        };
        let parsed: ProfilesFile = serde_json::from_slice(&data)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
        if parsed.version != 1 {
            return Err("unsupported profiles file version".into());
        }
        let mut names = std::collections::HashSet::new();
        for name in parsed.profiles.keys() {
            validate_name(name)?;
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(format!("conflicting profile names for {name}"));
            }
        }
        Ok(parsed.profiles)
    }

    pub fn write_profiles(&self, map: &BTreeMap<String, ProfileMeta>) -> Result<(), String> {
        let path = self.profiles_file();
        let file = ProfilesFile {
            version: 1,
            profiles: map.clone(),
        };
        write_json_atomic(&path, &file)
            .map_err(|e| format!("could not write {}: {e}", path.display()))
    }

    pub fn update_profiles<T>(
        &self,
        update: impl FnOnce(&mut BTreeMap<String, ProfileMeta>) -> Result<T, String>,
    ) -> Result<T, String> {
        let _lock = lock(&self.base_dir.join("profiles.lock")).map_err(|e| e.to_string())?;
        let mut profiles = self.read_profiles()?;
        let result = update(&mut profiles)?;
        self.write_profiles(&profiles)?;
        Ok(result)
    }

    pub fn check_path(&self, name: &str) -> Result<(), String> {
        validate_name(name)?;
        let dir = self.base_dir.join("profiles");
        for path in [
            dir.clone(),
            self.xdg_home(name),
            self.xdg_home(name).join("instabox"),
            self.xdg_home(name).join("instabox/credentials.json"),
        ] {
            if path.is_symlink() {
                return Err(format!("refusing linked profile path {}", path.display()));
            }
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => Some(entries),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        if let Some(entries) = entries {
            for entry in entries {
                let found = entry.map_err(|e| e.to_string())?.file_name();
                let found = found.to_string_lossy();
                if found != name && found.eq_ignore_ascii_case(name) {
                    return Err(format!("profile names differ only by case; use {found}"));
                }
            }
        }
        Ok(())
    }

    pub fn check_label(
        &self,
        entries: &BTreeMap<String, ProfileMeta>,
        name: &str,
    ) -> Result<(), String> {
        self.check_path(name)?;
        if let Some(found) = entries
            .keys()
            .find(|n| n.as_str() != name && n.eq_ignore_ascii_case(name))
        {
            return Err(format!("This profile is spelled {found}"));
        }
        Ok(())
    }

    pub fn ensure_entry(&self, name: &str) -> Result<(), String> {
        self.update_profiles(|map| {
            self.check_label(map, name)?;
            create_private_dir(&self.xdg_home(name))
                .map_err(|e| format!("could not create profile folder: {e}"))?;
            if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(name.to_string()) {
                slot.insert(ProfileMeta {
                    created_at: now_secs(),
                    ..ProfileMeta::default()
                });
            }
            Ok(())
        })
    }

    pub fn record_whoami(&self, name: &str) -> Result<Option<Whoami>, String> {
        validate_name(name)?;
        let Some(info) = self.whoami(Some(name)) else {
            return Ok(None);
        };
        self.update_profiles(|map| {
            if let Some(entry) = map.get_mut(name) {
                entry.user_id = info.user_id.clone();
                entry.email = info.email.clone();
            }
            Ok(())
        })?;
        Ok(Some(info))
    }

    pub fn is_signed_in(&self, name: &str) -> bool {
        fs::metadata(
            self.xdg_home(name)
                .join("instabox")
                .join("credentials.json"),
        )
        .map(|m| m.is_file())
        .unwrap_or(false)
    }

    pub fn apply_profile_env(&self, cmd: &mut Command, profile: Option<&str>) {
        match profile {
            Some(name) => {
                keep_git_config(&self.base_dir.join("profiles"), &self.xdg_home(name));
                cmd.env("XDG_CONFIG_HOME", self.xdg_home(name))
                    .env_remove("INSTABOX_API_KEY")
                    .env_remove("INSTAADE_PROFILE");
            }
            None => {
                cmd.env_remove("INSTAADE_PROFILE");
            }
        }
    }

    pub fn base_command(&self, profile: Option<&str>) -> Command {
        let mut cmd = Command::new(&self.bin);
        self.apply_profile_env(&mut cmd, profile);
        cmd
    }

    pub fn whoami(&self, profile: Option<&str>) -> Option<Whoami> {
        let mut cmd = self.base_command(profile);
        cmd.arg("whoami")
            .arg("--json")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null());
        let out = output_with_timeout(&mut cmd, Duration::from_secs(15)).ok()?;
        if !out.status.success() {
            return None;
        }
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let user_id = v.get("userId").and_then(|id| {
            if let Some(s) = id.as_str() {
                Some(s.to_string())
            } else if id.is_number() {
                Some(id.to_string())
            } else {
                None
            }
        });
        let email = v
            .get("email")
            .or_else(|| v.get("login"))
            .and_then(|e| e.as_str())
            .map(str::to_string);
        Some(Whoami { user_id, email })
    }
}

/// The default profile, which `instaade profile use` picks. None: plain instabox.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Selection {
    profile: Option<String>,
}

impl Store {
    fn selection_file(&self) -> PathBuf {
        self.base_dir.join("selection.json")
    }

    pub fn selected(&self) -> Result<Option<String>, String> {
        let path = self.selection_file();
        match fs::read(&path) {
            Ok(b) => serde_json::from_slice::<Selection>(&b)
                .map(|s| s.profile)
                .map_err(|e| format!("{} is not valid JSON: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("could not read {}: {e}", path.display())),
        }
    }

    pub fn select(&self, profile: Option<&str>) -> Result<(), String> {
        let path = self.selection_file();
        let selection = Selection {
            profile: profile.map(str::to_string),
        };
        write_json_atomic(&path, &selection)
            .map_err(|e| format!("could not write {}: {e}", path.display()))
    }

    /// The `--json` answer of an instabox command, run as `profile`.
    pub fn query(&self, profile: Option<&str>, args: &[&str]) -> Result<serde_json::Value, String> {
        let mut cmd = self.base_command(profile);
        cmd.args(args)
            .arg("--json")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out =
            output_with_timeout(&mut cmd, Duration::from_secs(45)).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "instabox {} failed with {}",
                args.join(" "),
                out.status
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
    }
}

/// A profile name, or `@default` for the plain instabox sign-in.
pub fn validate_selector(name: &str) -> Result<(), String> {
    if name == "@default" {
        Ok(())
    } else {
        validate_name(name)
    }
}

pub fn config_dir() -> PathBuf {
    let path = |k| env_nonempty(k).map(PathBuf::from);
    let dir = path("INSTAADE_CONFIG_HOME").unwrap_or_else(|| {
        path("XDG_CONFIG_HOME")
            .unwrap_or_else(|| {
                path(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .unwrap_or_default()
                    .join(".config")
            })
            .join("instaade")
    });
    // instabox gets folders below it, which must not move with the current folder.
    std::path::absolute(&dir).unwrap_or(dir)
}

/// git reads its settings and its global ignore file below XDG_CONFIG_HOME. A profile that hid
/// them would let `instabox push` upload files the user ignores, so the profile links to them.
/// The link follows the user's config folder of this run.
fn keep_git_config(profiles: &Path, profile: &Path) {
    #[cfg(unix)]
    {
        let own = env_nonempty("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env_nonempty("HOME").map(|h| PathBuf::from(h).join(".config")));
        let Some(git) = own.and_then(|c| std::path::absolute(c.join("git")).ok()) else {
            return;
        };
        // Run from inside a profile, the user's own folder is not known: the link stays.
        if git.starts_with(profiles) || !profile.is_dir() {
            return;
        }
        let link = profile.join("git");
        let warn = |e: io::Error| {
            eprintln!("instaade: warning: your git settings are not linked: {e}");
        };
        match link.symlink_metadata() {
            Ok(found) if found.is_symlink() => {
                let old = fs::read_link(&link).unwrap_or_default();
                if old == git {
                    return;
                }
                if let Err(e) = fs::remove_file(&link) {
                    return warn(e);
                }
                eprintln!(
                    "instaade: note: {} no longer points to {}",
                    link.display(),
                    old.display()
                );
            }
            Ok(_) => {
                if git.is_dir() {
                    eprintln!(
                        "instaade: warning: {} hides your git settings in this profile",
                        link.display()
                    );
                }
                return;
            }
            Err(_) => {}
        }
        if git.is_dir()
            && let Err(e) = std::os::unix::fs::symlink(&git, &link)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            warn(e);
        }
    }
    #[cfg(not(unix))]
    let _ = (profiles, profile);
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

pub fn lock(path: &Path) -> io::Result<fs::File> {
    create_private_dir(path.parent().unwrap())?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap();
    create_private_dir(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

pub fn output_with_timeout(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    cmd.stdin(Stdio::null());
    let mut child = cmd.spawn()?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = stdout_pipe.take() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = stderr_pipe.take() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();

                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("command timed out after {}s", timeout.as_secs()),
                    ));
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub fn exit_status_code(status: &ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

/// Whether `bin` is a program that can be started: a path to a file, or a name on PATH.
pub fn has_bin(bin: &OsStr) -> bool {
    if Path::new(bin).components().count() > 1 {
        return Path::new(bin).is_file();
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|d| d.join(bin).is_file())
}

pub fn is_self_bin(bin: &OsStr) -> bool {
    let Ok(me) = env::current_exe() else {
        return false;
    };
    let Ok(me) = fs::canonicalize(me) else {
        return false;
    };
    if Path::new(bin).components().count() > 1 {
        if let Ok(other) = fs::canonicalize(bin) {
            return me == other;
        }
        return false;
    }
    let current_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let path_env = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path_env) {
        let dir = if dir.is_absolute() {
            dir
        } else {
            current_dir.join(dir)
        };
        let candidate = dir.join(bin);
        if let Ok(other) = fs::canonicalize(&candidate)
            && me == other
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_are_safe_folder_names() {
        for ok in ["work", "a", "A_1.b-c", "_x", "work-2.example.com"] {
            assert!(validate_name(ok).is_ok(), "{ok} should be valid");
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            "-x",
            "a/b",
            "a\\b",
            "a b",
            "work@x.io/x",
            "é",
            &"a".repeat(65),
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be invalid");
        }
    }
}
