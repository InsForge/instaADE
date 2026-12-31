use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

const FAKE_PYTHON: &str = r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

argv = sys.argv[1:]
xdg = os.environ.get("XDG_CONFIG_HOME")
if not xdg:
    xdg = str(Path.home() / ".config")
cfg = Path(xdg) / "instabox"
cfg.mkdir(parents=True, exist_ok=True)

log_path = os.environ.get("FAKE_LOG")
if log_path:
    with open(log_path, "a") as f:
        f.write(json.dumps({
            "argv": argv,
            "xdg": os.environ.get("XDG_CONFIG_HOME"),
            "api_key": os.environ.get("INSTABOX_API_KEY"),
            "instaade_profile": os.environ.get("INSTAADE_PROFILE"),
        }) + "\n")

def machines_path():
    return Path(xdg) / "fake-machines.json"

def load_machines():
    p = machines_path()
    return json.loads(p.read_text()) if p.exists() else []

api_key = os.environ.get("INSTABOX_API_KEY")
cmd = argv[0] if argv else ""

if cmd == "logout":
    sys.exit(99)

if cmd == "whoami":
    if api_key:
        print(json.dumps({"userId": 999, "email": "apikey@example.test"}))
        sys.exit(0)
    cred = cfg / "credentials.json"
    if not cred.exists() and os.environ.get("FAKE_USER"):
        print(json.dumps({"userId":int(os.environ["FAKE_USER"]), "login":"fake@example.test"}))
        sys.exit(0)
    if not cred.exists():
        sys.exit(3)
    data = json.loads(cred.read_text())
    print(json.dumps({"userId": data.get("userId", 1), "email": data.get("email", "")}))
    sys.exit(0)

if cmd == "login":
    if os.environ.get("FAKE_LOGIN_FAIL") == "1":
        print("fake login failed", file=sys.stderr)
        sys.exit(1)
    user_id = int(os.environ.get("FAKE_LOGIN_USER", "123"))
    email = os.environ.get("FAKE_LOGIN_EMAIL", "user@example.test")
    (cfg / "credentials.json").write_text(json.dumps({"userId": user_id, "email": email}))
    ssh = cfg / "ssh"
    ssh.mkdir(exist_ok=True)
    (ssh / "id_ed25519").write_text("KEY-" + str(user_id))
    (cfg / "workspace.json").write_text(json.dumps({"defaults": {}}))
    print("logged in")
    sys.exit(0)

if cmd == "workspace" and os.environ.get("FAKE_WORKSPACE_FAIL") == "1":
    sys.exit(1)

if cmd == "ls":
    if os.environ.get("WAIT_FOR_FIRST_ROW") and Path(xdg).name == "slow":
        import time
        until = time.monotonic() + 6
        while not Path(os.environ["WAIT_FOR_FIRST_ROW"]).exists():
            if time.monotonic() > until:
                sys.exit(9)
            time.sleep(.02)
    ms = load_machines()
    print(json.dumps(ms))
    sys.exit(int(os.environ.get("FAKE_EXIT_CODE", "0")))

print(json.dumps({
    "cmd": argv,
    "xdg": os.environ.get("XDG_CONFIG_HOME"),
    "api_key": os.environ.get("INSTABOX_API_KEY"),
}))
sys.exit(int(os.environ.get("FAKE_EXIT_CODE", "0")))
"#;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("instaade-cli-test-{}-{}", std::process::id(), n));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct Rig {
    _tmp: TempDir,
    home: PathBuf,
    default_xdg: PathBuf,
    config_home: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let tmp = TempDir::new();
        let home = tmp.path.join("home");
        let default_xdg = home.join(".config");
        let config_home = default_xdg.join("instaade");
        fs::create_dir_all(&default_xdg).unwrap();
        let bin = tmp.path.join("fake-instabox");
        fs::write(&bin, FAKE_PYTHON).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let log = tmp.path.join("calls.jsonl");
        Self {
            _tmp: tmp,
            home,
            default_xdg,
            config_home,
            bin,
            log,
        }
    }

    fn cmd(&self, args: &[&str], envs: &[(&str, &str)]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_instaade"));
        c.args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.default_xdg)
            .env("INSTAADE_CONFIG_HOME", &self.config_home)
            .env("INSTAADE_INSTABOX_BIN", &self.bin)
            .env("FAKE_LOG", &self.log)
            .env_remove("INSTAADE_PROFILE")
            .env_remove("INSTABOX_API_KEY")
            .env_remove("FAKE_LOGIN_FAIL");
        for (k, v) in envs {
            c.env(k, v);
        }
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args, &[]).output().unwrap()
    }

    fn run_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        self.cmd(args, envs).output().unwrap()
    }

    fn entries(&self) -> Vec<Value> {
        let Ok(data) = fs::read_to_string(&self.log) else {
            return Vec::new();
        };
        data.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn clear_log(&self) {
        let _ = fs::remove_file(&self.log);
    }

    fn log_for(&self, first: &str) -> Vec<Value> {
        self.entries()
            .into_iter()
            .filter(|e| {
                e.get("argv")
                    .and_then(|a| a.get(0))
                    .and_then(|v| v.as_str())
                    == Some(first)
            })
            .collect()
    }

    fn give_machine(&self, profile: &str, id: &str, org: &str) {
        let machines = serde_json::json!([{"id":id,"name":id,"state":"running","orgId":org}]);
        fs::write(
            self.profile_xdg(profile).join("fake-machines.json"),
            serde_json::to_vec(&machines).unwrap(),
        )
        .unwrap();
    }

    fn profile_xdg(&self, name: &str) -> PathBuf {
        self.config_home.join("profiles").join(name)
    }
}

fn ok(out: &Output) {
    assert!(
        out.status.success(),
        "expected success, got {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json_out(out: &Output) -> Value {
    serde_json::from_str(&stdout(out)).unwrap_or_else(|e| {
        panic!(
            "not JSON: {e}\nstdout: {}\nstderr: {}",
            stdout(out),
            stderr(out)
        )
    })
}

#[test]
fn no_command_is_local_help_and_never_starts_the_instabox_installer() {
    let r = Rig::new();
    for args in [&[][..], &["--profile", "personal"][..]] {
        let result = r.run(args);
        ok(&result);
        assert!(stdout(&result).contains("instaade ls --all -i"));
    }
    assert!(r.entries().is_empty());
}

#[test]
fn scripted_listings_are_quiet_and_never_wait_for_a_key() {
    let r = Rig::new();
    for args in [&["ls", "--all", "--json"][..], &["accounts", "--json"]] {
        let result = r.run(args);
        ok(&result);
        assert!(result.stderr.is_empty());
        assert_eq!(json_out(&result), serde_json::json!([]));
    }
    let plain = r.run(&["ls", "--all"]);
    ok(&plain);
    assert!(stdout(&plain).starts_with("ACCOUNT"));
    assert!(plain.stderr.is_empty());
    assert!(!plain.stdout.contains(&27));
    assert_eq!(code(&r.run(&["ls", "--all", "--interactive"])), 2);
    assert_eq!(code(&r.run(&["ls", "--all", "-i", "--json"])), 2);
}

#[cfg(unix)]
#[test]
fn terminal_shows_progress_then_each_account_and_lets_me_filter_without_connecting() {
    let r = Rig::new();
    for (profile, id) in [("fast", "1"), ("slow", "2")] {
        ok(&r.run_env(
            &["profile", "login", profile],
            &[
                ("FAKE_LOGIN_USER", id),
                ("FAKE_LOGIN_EMAIL", &format!("{profile}@example.test")),
            ],
        ));
        let machine = serde_json::json!([{"id":format!("m_{id}"),"name":format!("dev-{profile}"),"state":"running","orgId":"engineering"}]);
        fs::write(
            r.profile_xdg(profile).join("fake-machines.json"),
            serde_json::to_vec(&machine).unwrap(),
        )
        .unwrap();
    }
    let base = r.cmd(&[], &[]);
    let mut cmd = Command::new("python3");
    for (key, value) in base.get_envs() {
        if let Some(v) = value {
            cmd.env(key, v);
        } else {
            cmd.env_remove(key);
        }
    }
    let result = cmd
        .arg("-c")
        .arg(include_str!("terminal.py"))
        .arg(base.get_program())
        .output()
        .unwrap();
    ok(&result);
    assert!(r.log_for("ssh").is_empty());
}

#[test]
fn plain_passthrough_keeps_args_env_and_exit_code() {
    let r = Rig::new();
    let out = r.run_env(
        &["ls", "--json", "--server", "https://example.test"],
        &[("INSTABOX_API_KEY", "ibk_secret"), ("FAKE_EXIT_CODE", "7")],
    );
    assert_eq!(code(&out), 7);
    let entries = r.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]["argv"],
        serde_json::json!(["ls", "--json", "--server", "https://example.test"])
    );
    assert_eq!(
        entries[0]["xdg"],
        Value::String(r.default_xdg.to_string_lossy().into_owned())
    );
    assert_eq!(entries[0]["api_key"], "ibk_secret");

    // help and --help also pass straight through to instabox
    r.clear_log();
    ok(&r.run(&["help"]));
    ok(&r.run(&["--help"]));
    let helps = r.entries();
    assert_eq!(helps[0]["argv"], serde_json::json!(["help"]));
    assert_eq!(helps[1]["argv"], serde_json::json!(["--help"]));
}

#[test]
fn profile_flag_maps_xdg_and_hides_api_key() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    ok(&r.run(&["profile", "add", "other"]));
    for args in [
        &["--profile", "work", "ls", "--json"][..],
        &["ls", "--profile", "work", "--json"][..],
        &["--profile=work", "ls", "--json"][..],
    ] {
        let out = r.run_env(args, &[("INSTABOX_API_KEY", "ibk_secret")]);
        ok(&out);
    }
    let expected_xdg = r.profile_xdg("work").to_string_lossy().into_owned();
    for e in r.entries() {
        assert_eq!(e["argv"], serde_json::json!(["ls", "--json"]));
        assert_eq!(e["xdg"], Value::String(expected_xdg.clone()));
        assert_eq!(e["api_key"], Value::Null);
    }

    // Unsigned profiles must return instabox's auth-required exit code (3), NOT use INSTABOX_API_KEY.
    r.clear_log();
    assert_eq!(
        code(&r.run_env(
            &["whoami"],
            &[
                ("INSTAADE_PROFILE", "work"),
                ("INSTABOX_API_KEY", "ibk_secret"),
            ],
        )),
        3
    );
    assert_eq!(
        code(&r.run_env(
            &["--profile", "other", "whoami"],
            &[("INSTABOX_API_KEY", "ibk_secret")]
        )),
        3
    );
    let entries = r.entries();
    assert_eq!(entries[0]["xdg"], Value::String(expected_xdg));
    assert_eq!(
        entries[1]["xdg"],
        Value::String(r.profile_xdg("other").to_string_lossy().into_owned())
    );
}

#[test]
fn double_dash_stops_profile_parsing() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    ok(&r.run(&[
        "--profile",
        "work",
        "exec",
        "box",
        "--",
        "echo",
        "--profile",
        "prod",
    ]));
    ok(&r.run(&["exec", "box", "--", "--profile"]));
    let entries = r.entries();
    assert_eq!(
        entries[0]["argv"],
        serde_json::json!(["exec", "box", "--", "echo", "--profile", "prod"])
    );
    assert_eq!(
        entries[0]["xdg"],
        Value::String(r.profile_xdg("work").to_string_lossy().into_owned())
    );
    assert_eq!(
        entries[1]["argv"],
        serde_json::json!(["exec", "box", "--", "--profile"])
    );
    assert_eq!(
        entries[1]["xdg"],
        Value::String(r.default_xdg.to_string_lossy().into_owned())
    );
}

#[test]
fn bad_profile_names_fail_before_spawning_instabox() {
    let r = Rig::new();
    for name in ["../evil", "a/b", ".hidden", "-x", "", "a b"] {
        let out = r.run(&["--profile", name, "ls"]);
        assert_eq!(code(&out), 2, "name {name:?} should fail: {}", stdout(&out));
    }
    assert_eq!(code(&r.run(&["--profile"])), 2);
    assert_eq!(code(&r.run(&["--profile", "a", "--profile", "b", "ls"])), 2);
    assert!(r.entries().is_empty(), "instabox must not run on bad flags");
    assert!(!r.config_home.join("profiles").exists());
}

#[test]
fn profile_login_ls_rm_never_delete_or_logout_or_touch_default() {
    let r = Rig::new();
    // A default ~/.config/instabox sign-in that is there already.
    let default_ib = r.default_xdg.join("instabox");
    fs::create_dir_all(&default_ib).unwrap();
    fs::write(
        default_ib.join("credentials.json"),
        "{\"userId\":777,\"email\":\"default@example.test\"}",
    )
    .unwrap();
    fs::create_dir_all(default_ib.join("ssh")).unwrap();
    fs::write(default_ib.join("ssh/id_ed25519"), "DEFAULT-KEY").unwrap();

    ok(&r.run_env(
        &["profile", "login", "personal"],
        &[
            ("FAKE_LOGIN_USER", "42"),
            ("FAKE_LOGIN_EMAIL", "me@example.test"),
        ],
    ));
    ok(&r.run_env(
        &[
            "profile",
            "login",
            "work",
            "--no-browser",
            "--provider",
            "github",
        ],
        &[
            ("FAKE_LOGIN_USER", "43"),
            ("FAKE_LOGIN_EMAIL", "work@example.test"),
        ],
    ));

    let p_creds = r.profile_xdg("personal").join("instabox/credentials.json");
    let w_creds = r.profile_xdg("work").join("instabox/credentials.json");
    assert!(
        fs::symlink_metadata(&p_creds)
            .unwrap()
            .file_type()
            .is_file()
    );
    assert!(
        fs::symlink_metadata(&w_creds)
            .unwrap()
            .file_type()
            .is_file()
    );
    assert_ne!(fs::read(&p_creds).unwrap(), fs::read(&w_creds).unwrap());

    let ls = json_out(&r.run(&["profile", "ls", "--json"]));
    let arr = ls.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["name"], "personal");
    assert_eq!(arr[0]["email"], "me@example.test");
    assert_eq!(arr[0]["signedIn"], true);
    assert_eq!(arr[1]["name"], "work");
    assert_eq!(arr[1]["email"], "work@example.test");

    let path_out = r.run(&["profile", "path", "work"]);
    assert_eq!(
        stdout(&path_out).trim(),
        r.profile_xdg("work").to_string_lossy()
    );

    // rm only removes from profiles.json; files on disk survive.
    ok(&r.run(&["profile", "rm", "work"]));
    assert!(!r.profiles_file_has("work"));
    assert!(w_creds.exists(), "credentials.json must survive profile rm");
    assert!(
        r.profile_xdg("work")
            .join("instabox/ssh/id_ed25519")
            .exists(),
        "ssh keys must survive profile rm"
    );

    // work still reachable by direct XDG home, personal still reachable via --profile
    let direct = Command::new(&r.bin)
        .args(["whoami"])
        .env("XDG_CONFIG_HOME", r.profile_xdg("work"))
        .output()
        .unwrap();
    ok(&direct);
    let via_profile = r.run(&["--profile", "personal", "whoami"]);
    ok(&via_profile);
    assert_eq!(json_out(&via_profile)["userId"], 42);

    // Default ~/.config/instabox was never moved, replaced, or rewritten.
    assert!(
        fs::symlink_metadata(default_ib.join("credentials.json"))
            .unwrap()
            .file_type()
            .is_file()
    );
    assert_eq!(
        fs::read_to_string(default_ib.join("credentials.json")).unwrap(),
        "{\"userId\":777,\"email\":\"default@example.test\"}"
    );
    assert_eq!(
        fs::read_to_string(default_ib.join("ssh/id_ed25519")).unwrap(),
        "DEFAULT-KEY"
    );

    let logins: Vec<Value> = r
        .log_for("login")
        .into_iter()
        .filter(|e| e["argv"].as_array().map(|a| a.len()).unwrap_or(0) > 1)
        .collect();
    assert_eq!(logins.len(), 1);
    assert_eq!(
        logins[0]["argv"],
        serde_json::json!(["login", "--no-browser", "--provider", "github"])
    );
    assert!(r.log_for("logout").is_empty(), "never run instabox logout");
}

impl Rig {
    fn profiles_file_has(&self, name: &str) -> bool {
        let data: Value = serde_json::from_str(
            &fs::read_to_string(self.config_home.join("profiles.json")).unwrap(),
        )
        .unwrap();
        data["profiles"].get(name).is_some()
    }
}

#[test]
fn failed_login_keeps_old_credentials_and_exit_code() {
    let r = Rig::new();
    ok(&r.run_env(
        &["profile", "login", "personal"],
        &[("FAKE_LOGIN_USER", "42"), ("FAKE_LOGIN_EMAIL", "a@b.test")],
    ));
    let cred_path = r.profile_xdg("personal").join("instabox/credentials.json");
    let before = fs::read(&cred_path).unwrap();

    let out = r.run_env(
        &["profile", "login", "personal"],
        &[("FAKE_LOGIN_FAIL", "1")],
    );
    assert_eq!(code(&out), 1);
    assert_eq!(fs::read(&cred_path).unwrap(), before);
    assert!(r.log_for("logout").is_empty());
}

#[test]
fn self_bin_guard_blocks_recursion() {
    let r = Rig::new();
    let self_exe = env!("CARGO_BIN_EXE_instaade");
    let out = r.run_env(&["ls"], &[("INSTAADE_INSTABOX_BIN", self_exe)]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("itself"));
}

#[test]
fn profiles_register_both_login_forms_and_reject_case_collisions() {
    let r = Rig::new();
    ok(&r.run_env(
        &["--profile", "work", "login"],
        &[("FAKE_LOGIN_USER", "42")],
    ));
    assert!(r.profiles_file_has("work"));
    assert_eq!(code(&r.run(&["profile", "login", "Work"])), 2);
    assert_eq!(code(&r.run(&["--profile", "WORK", "login"])), 2);
    assert_eq!(
        json_out(&r.run(&["--profile", "work", "whoami"]))["userId"],
        42
    );
    ok(&r.run_env(
        &["profile", "login", "personal"],
        &[("FAKE_LOGIN_USER", "46")],
    ));
    ok(&r.run(&["profile", "use", "work"]));
    assert_eq!(json_out(&r.run(&["whoami"]))["userId"], 42);
    assert_eq!(
        json_out(&r.run(&["--profile", "personal", "whoami"]))["userId"],
        46
    );
    assert_eq!(
        json_out(&r.run(&["accounts", "--json"]))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    ok(&r.run(&["profile", "use", "@default"]));
    assert_eq!(code(&r.run(&["whoami"])), 3);
    assert_ne!(
        code(&r.run(&["--profile", "missing@example.test", "ls"])),
        0
    );
}

#[test]
fn concurrent_profile_adds_keep_every_entry() {
    let r = Rig::new();
    let children: Vec<_> = (0..12)
        .map(|i| {
            r.cmd(&["profile", "add", &format!("p{i}")], &[])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success())
    }
    assert_eq!(
        json_out(&r.run(&["profile", "ls", "--json"]))
            .as_array()
            .unwrap()
            .len(),
        12
    );
}

#[test]
fn all_profiles_reports_the_account_for_each_machine_and_honors_workspace() {
    let r = Rig::new();
    for (name, id, email, org) in [
        ("work", "42", "w@example.test", "org_team"),
        ("personal", "21", "p@example.test", "org_home"),
    ] {
        ok(&r.run_env(
            &["profile", "login", name],
            &[("FAKE_LOGIN_USER", id), ("FAKE_LOGIN_EMAIL", email)],
        ));
        r.give_machine(name, &format!("m_{id}"), org);
    }
    let all = json_out(&r.run(&["ls", "--all", "--json"]));
    assert_eq!(all.as_array().unwrap().len(), 2);
    let filtered = json_out(&r.run(&["ls", "--all-profiles", "--org", "org_team", "--json"]));
    assert_eq!(filtered.as_array().unwrap().len(), 1);
    assert_eq!(filtered[0]["account"], "w@example.test");
    assert_eq!(filtered[0]["profile"], "work");
}

#[test]
fn one_account_with_two_sign_ins_is_listed_once() {
    let r = Rig::new();
    for name in ["a", "b"] {
        ok(&r.run_env(
            &["profile", "login", name],
            &[("FAKE_LOGIN_USER", "42"), ("FAKE_LOGIN_EMAIL", "a@b.test")],
        ));
        r.give_machine(name, "m_1", "org");
    }
    assert_eq!(
        json_out(&r.run(&["ls", "--all", "--json"]))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let accounts = json_out(&r.run(&["accounts", "--json"]));
    assert_eq!(accounts.as_array().unwrap().len(), 1);
    assert_eq!(accounts[0]["aliases"], serde_json::json!(["b"]));
}

#[test]
fn a_mistyped_profile_runs_nothing_and_makes_no_folder() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    for args in [
        &["--profile", "wrok", "ls"][..],
        &["profile", "use", "wrok"],
    ] {
        let out = r.run(args);
        assert_eq!(code(&out), 2);
        assert!(stderr(&out).contains("there is no profile 'wrok'"));
    }
    assert!(r.entries().is_empty());
    assert!(!r.profile_xdg("wrok").exists());
}

#[test]
fn the_default_profile_keeps_to_commands_of_an_account_and_goes_with_its_name() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    ok(&r.run(&["profile", "use", "work"]));
    let own = r.default_xdg.to_string_lossy().into_owned();
    for args in [&["version"][..], &["--version"]] {
        r.clear_log();
        r.run(args);
        assert_eq!(r.entries()[0]["xdg"], own, "{args:?}");
    }
    r.clear_log();
    r.run(&["create"]);
    assert_eq!(
        r.entries()[0]["xdg"],
        r.profile_xdg("work").to_string_lossy().as_ref()
    );
    ok(&r.run(&["profile", "rm", "work"]));
    r.clear_log();
    r.run(&["create"]);
    assert_eq!(r.entries()[0]["xdg"], own);
}

#[test]
fn another_server_never_drops_the_default_profile_quietly() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    ok(&r.run(&["profile", "use", "work"]));
    for args in [
        &["rm", "box", "--server", "https://example.test"][..],
        &["logout", "--server=https://example.test"],
        &["--server", "https://example.test", "rm", "box"],
    ] {
        let out = r.run(args);
        assert_eq!(code(&out), 2, "{args:?}");
        assert!(stderr(&out).contains("--profile work"));
    }
    assert!(r.entries().is_empty());
    ok(&r.run(&[
        "--profile",
        "work",
        "ls",
        "--server",
        "https://example.test",
    ]));
}

#[test]
fn a_profile_flag_meant_for_the_sandbox_is_never_taken() {
    let r = Rig::new();
    for name in ["work", "prod"] {
        ok(&r.run(&["profile", "add", name]));
    }
    ok(&r.run(&["profile", "use", "work"]));
    for args in [
        &["exec", "box", "aws", "s3", "ls", "--profile", "prod"][..],
        &["ssh", "box", "--profile", "prod"],
        &["ls", "--json", "--profile=prod"],
    ] {
        let out = r.run(args);
        assert_eq!(code(&out), 2, "{args:?}");
        assert!(stderr(&out).contains("--profile before"));
    }
    assert!(r.entries().is_empty());
    ok(&r.run(&["ssh", "--profile", "prod", "box"]));
    assert_eq!(
        r.entries()[0]["xdg"],
        r.profile_xdg("prod").to_string_lossy().as_ref()
    );
}

#[test]
fn no_argument_shape_drops_the_default_profile() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    ok(&r.run(&["profile", "use", "work"]));
    for args in [
        &["--", "logout"][..],
        &["--quiet", "--", "rm", "box"],
        &["--", "rm", "box", "--server", "https://example.test"],
        &["--profile", "work", "--", "mcp", "init", "claude"],
        &["logout", "-server", "https://example.test"],
        &["rm", "box", "-server=https://example.test"],
        &["--bogus", "value", "logout"],
        &[
            "-server",
            "https://example.test",
            "--profile",
            "work",
            "mcp",
            "init",
            "claude",
        ],
        &[
            "--profile",
            "work",
            "-ca-cert",
            "/tmp/ca",
            "mcp",
            "init",
            "claude",
        ],
    ] {
        let out = r.run(args);
        assert_eq!(code(&out), 2, "{args:?}");
    }
    assert!(r.entries().is_empty());
    let work = r.profile_xdg("work");
    for args in [&["", "logout"][..], &["-quiet", "rm", "box"]] {
        r.clear_log();
        r.run(args);
        assert_eq!(
            r.entries()[0]["xdg"],
            work.to_string_lossy().as_ref(),
            "{args:?}"
        );
    }
    r.clear_log();
    ok(&r.run(&["-profile", "work", "ls"]));
    assert_eq!(r.entries()[0]["xdg"], work.to_string_lossy().as_ref());
}

#[test]
fn mcp_init_is_refused_for_a_profile() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    let out = r.run(&["--profile", "work", "mcp", "init", "claude"]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("instaade --profile work mcp start"));
    assert!(r.entries().is_empty());
}

#[cfg(unix)]
#[test]
fn a_profile_keeps_the_git_settings_of_the_user() {
    let r = Rig::new();
    fs::create_dir_all(r.default_xdg.join("git")).unwrap();
    fs::write(r.default_xdg.join("git/ignore"), ".env\n").unwrap();
    ok(&r.run(&["profile", "add", "work"]));
    ok(&r.run(&["--profile", "work", "ls"]));
    let seen = fs::read_to_string(r.profile_xdg("work").join("git/ignore")).unwrap();
    assert_eq!(seen, ".env\n");
}

#[cfg(unix)]
#[test]
fn the_git_link_follows_the_users_folder() {
    let r = Rig::new();
    let other = r.home.join("other");
    for (dir, text) in [(&r.default_xdg, "mine"), (&other, "other")] {
        fs::create_dir_all(dir.join("git")).unwrap();
        fs::write(dir.join("git/ignore"), text).unwrap();
    }
    ok(&r.run(&["profile", "add", "work"]));
    let seen = || fs::read_to_string(r.profile_xdg("work").join("git/ignore")).unwrap();
    let other_env = other.to_string_lossy().into_owned();
    ok(&r.run_env(
        &["--profile", "work", "ls"],
        &[("XDG_CONFIG_HOME", &other_env)],
    ));
    assert_eq!(seen(), "other");
    ok(&r.run(&["--profile", "work", "ls"]));
    assert_eq!(seen(), "mine");
    // From inside a profile, the link stays as it is.
    let inside = r.profile_xdg("work").to_string_lossy().into_owned();
    ok(&r.run_env(
        &["--profile", "work", "ls"],
        &[("XDG_CONFIG_HOME", &inside)],
    ));
    assert_eq!(seen(), "mine");
}

#[test]
fn names_from_the_server_cannot_steer_the_terminal() {
    let r = Rig::new();
    ok(&r.run_env(
        &["profile", "login", "work"],
        &[("FAKE_LOGIN_EMAIL", "a\u{1b}[2J\u{202e}@b.test")],
    ));
    r.give_machine("work", "m_1", "org\u{1b}]0;x\u{7}");
    for args in [&["accounts"][..], &["ls", "--all"], &["profile", "ls"]] {
        let out = stdout(&r.run(args));
        assert!(
            !out.contains('\u{1b}') && !out.contains('\u{202e}'),
            "{out:?}"
        );
    }
}

#[test]
fn a_profile_without_a_sign_in_is_not_a_failure() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "later"]));
    let out = r.run(&["accounts", "--json"]);
    ok(&out);
    assert_eq!(json_out(&out)[0]["signedIn"], false);
    ok(&r.run(&["ls", "--all", "--json"]));
}

#[test]
fn a_workspace_list_that_fails_is_reported() {
    let r = Rig::new();
    ok(&r.run(&["profile", "login", "work"]));
    let out = r.run_env(
        &["ls", "--all", "--org", "team", "--json"],
        &[("FAKE_WORKSPACE_FAIL", "1")],
    );
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("workspace ls"));
}

#[test]
fn a_name_that_was_removed_says_that_its_folder_is_signed_in() {
    let r = Rig::new();
    ok(&r.run(&["profile", "login", "work"]));
    ok(&r.run(&["profile", "rm", "work"]));
    let out = r.run(&["profile", "add", "work"]);
    assert!(stdout(&out).contains("has a sign-in"), "{}", stdout(&out));
}

#[cfg(unix)]
#[test]
fn one_linked_profile_does_not_stop_the_others() {
    let r = Rig::new();
    for name in ["bad", "work"] {
        ok(&r.run(&["profile", "add", name]));
    }
    fs::remove_dir(r.profile_xdg("bad")).unwrap();
    std::os::unix::fs::symlink(&r.home, r.profile_xdg("bad")).unwrap();
    ok(&r.run(&["--profile", "work", "ls"]));
    ok(&r.run(&["profile", "ls"]));
    assert_eq!(code(&r.run(&["ls", "--all", "--json"])), 1);
    ok(&r.run(&["profile", "rm", "bad"]));
}

#[cfg(unix)]
#[test]
fn profile_folders_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    for dir in [r.config_home.clone(), r.profile_xdg("work")] {
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700,
            "{dir:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_linked_profile_folder_is_refused() {
    let r = Rig::new();
    ok(&r.run(&["profile", "add", "work"]));
    let elsewhere = r.home.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::remove_dir(r.profile_xdg("work")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.profile_xdg("work")).unwrap();
    assert_eq!(code(&r.run(&["--profile", "work", "ls"])), 2);
    assert!(r.entries().is_empty());
}

#[test]
fn asking_for_help_creates_no_profile() {
    let r = Rig::new();
    ok(&r.run(&["profile", "login", "typo", "--help"]));
    assert!(r.entries().is_empty());
    assert!(!r.profile_xdg("typo").exists());
}
