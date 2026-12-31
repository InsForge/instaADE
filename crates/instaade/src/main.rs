mod listing;
mod profiles;
mod terminal;

use profiles::{Store, exit_status_code, is_self_bin, validate_name, validate_selector};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::process::Stdio;

const START: &str = "\
instaade: instabox with one profile for each account

  instaade profile login work     Sign in a profile
  instaade profile use work       Make it the default of instaade
  instaade --profile work ls      Run one instabox command as a profile
  instaade accounts               List sign-ins and workspaces
  instaade ls --all               Show the machines of every sign-in
  instaade ls --all -i            Find a machine and show its SSH command
  instaade profile help           All profile commands
  instaade help                   The instabox command reference
";

const PROFILE_HELP: &str = "\
instaade: the instabox CLI with named profiles, one for each account

All sign-ins:
  instaade accounts [--json]                sign-ins and workspaces (* marks the default)
  instaade ls --all [--org NAME] [--json]   machines of every sign-in (also --all-profiles)
  instaade ls --all -i                      filter, select a machine, show its SSH command
  instaade ls --all --no-progress           hide the progress bar

Without a profile and without a default:
  instaade <args...>                    runs `instabox <args...>` with your environment as it is

With a profile:
  instaade --profile <name> <args...>   runs `instabox <args...>` with XDG_CONFIG_HOME set to
                                        that profile's own folder, and without
                                        INSTABOX_API_KEY, which would hide the sign-in
  INSTAADE_PROFILE=<name> instaade ...  the same; --profile wins
  --profile may stand before or after the instabox command, never after `--`

Profile commands:
  instaade profile login <name> [flags...]  create the profile and run `instabox login [flags...]`
  instaade profile add <name>               create the profile without a sign-in
  instaade profile use <name|@default>      choose the default of instaade
  instaade profile ls [--json] [--refresh]  list profiles; --refresh asks `instabox whoami`
  instaade profile path <name>              print the XDG_CONFIG_HOME of a profile
  instaade profile rm <name>                forget the name; the folder with its sign-in
                                            and SSH keys stays

Files:
  $INSTAADE_CONFIG_HOME, else $XDG_CONFIG_HOME/instaade, else ~/.config/instaade.
  instaade never reads, copies or moves credentials.json between folders: instabox manages
  the sign-in and the SSH keys of each folder, and plain `instabox` stays as it was.

Environment:
  INSTAADE_CONFIG_HOME     folder for profiles.json, selection.json and profiles/
  INSTAADE_PROFILE         profile name for this shell
  INSTAADE_INSTABOX_BIN    the instabox program to run (default: instabox on PATH)

instabox commands exit with instabox's own exit code. A wrong use of instaade exits 2.
";

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    std::process::exit(run(args));
}

fn extract_profile(args: Vec<OsString>) -> Result<(Option<String>, Vec<OsString>), String> {
    let mut profile: Option<String> = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg.as_os_str() == OsStr::new("--") {
            rest.extend(args[i..].iter().cloned());
            break;
        }
        let s = arg.to_str();
        if s == Some("--profile") {
            if profile.is_some() {
                return Err("--profile given more than once".into());
            }
            let val = args
                .get(i + 1)
                .ok_or_else(|| "--profile needs a name".to_string())?
                .clone()
                .into_string()
                .map_err(|_| "profile name must be valid UTF-8".to_string())?;
            validate_selector(&val)?;
            profile = Some(val);
            i += 2;
            continue;
        }
        if let Some(eq) = s.and_then(|s| s.strip_prefix("--profile=")) {
            if profile.is_some() {
                return Err("--profile given more than once".into());
            }
            validate_selector(eq)?;
            profile = Some(eq.to_string());
            i += 1;
            continue;
        }
        rest.push(arg.clone());
        i += 1;
    }

    if profile.is_none()
        && let Some(env_profile) = env::var_os("INSTAADE_PROFILE").filter(|v| !v.is_empty())
    {
        let name = env_profile
            .into_string()
            .map_err(|_| "INSTAADE_PROFILE must be valid UTF-8".to_string())?;
        validate_selector(&name)?;
        profile = Some(name);
    }
    Ok((profile, rest))
}

fn exec_instabox(store: &Store, profile: Option<&str>, args: &[OsString]) -> i32 {
    let mut cmd = store.base_command(profile);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let failed = |err: io::Error| {
        eprintln!("instaade: could not run instabox: {err}");
        if err.kind() == io::ErrorKind::NotFound {
            127
        } else {
            1
        }
    };
    // On Unix instabox takes this process over, so signals and the terminal reach it as they are.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        failed(cmd.exec())
    }
    #[cfg(not(unix))]
    {
        cmd.status()
            .map(|s| exit_status_code(&s))
            .unwrap_or_else(failed)
    }
}

fn run(args: Vec<OsString>) -> i32 {
    dispatch(Store::from_env(), args).unwrap_or_else(|err| {
        eprintln!("instaade: {err}");
        2
    })
}

/// Commands that say nothing about an account, so the default profile does not apply to them.
fn needs_no_account(command: &str) -> bool {
    matches!(
        command,
        "update" | "version" | "help" | "--help" | "--version" | "completion" | "skills"
    )
}

fn dispatch(store: Store, args: Vec<OsString>) -> Result<i32, String> {
    if is_self_bin(&store.bin) {
        return Err("INSTAADE_INSTABOX_BIN points to instaade itself".into());
    }
    let (explicit, rest) = extract_profile(args)?;
    if rest.is_empty() {
        // The instabox npm launcher reads an empty command as a request to install.
        print!("{START}");
        return Ok(0);
    }
    let command = rest.first().and_then(|a| a.to_str()).unwrap_or("");
    if command == "profile" {
        return Ok(run_profile_cmd(&store, &rest[1..]));
    }
    if command == "accounts" {
        return listing::list(&store, &rest[1..], false);
    }
    if matches!(command, "ls" | "list")
        && rest
            .iter()
            .skip(1)
            .take_while(|s| *s != "--")
            .any(|s| s == "--all" || s == "--all-profiles")
    {
        if explicit.is_some() && env::var_os("INSTAADE_PROFILE").is_none() {
            return Err("Choose either --all or --profile".into());
        }
        return listing::list(&store, &rest[1..], true);
    }
    let profile = match explicit {
        Some(name) => Some(name),
        // A command for another server must not get the default profile's sign-in.
        None if needs_no_account(command)
            || rest
                .iter()
                .take_while(|s| *s != "--")
                .any(|s| s == "--server" || s.to_string_lossy().starts_with("--server=")) =>
        {
            None
        }
        None => store.selected()?,
    };
    let Some(name) = profile.filter(|n| n != "@default") else {
        return Ok(exec_instabox(&store, None, &rest));
    };
    validate_name(&name)?;
    let profiles = store.read_profiles()?;
    store.check_label(&profiles, &name)?;
    if command == "login" {
        let mut login = vec![name];
        login.extend(str_args(&rest[1..])?);
        return Ok(profile_login(&store, &login));
    }
    // A mistyped name must not become a new, empty sign-in folder.
    if !profiles.contains_key(&name) {
        return Err(format!(
            "there is no profile '{name}'. Sign it in with: instaade profile login {name}"
        ));
    }
    Ok(exec_instabox(&store, Some(&name), &rest))
}

fn profile_use(store: &Store, args: &[String]) -> Result<i32, String> {
    let [name] = args else {
        return Err("usage: instaade profile use <name|@default>".into());
    };
    validate_selector(name)?;
    if name == "@default" {
        store.select(None)?;
    } else {
        if !store.read_profiles()?.contains_key(name) {
            return Err(format!("there is no profile '{name}'"));
        }
        store.select(Some(name))?;
    }
    println!("instaade now uses {name}");
    Ok(0)
}

fn str_args(args: &[OsString]) -> Result<Vec<String>, String> {
    args.iter()
        .map(|a| {
            a.clone()
                .into_string()
                .map_err(|_| "profile arguments must be valid UTF-8".to_string())
        })
        .collect()
}

fn run_profile_cmd(store: &Store, raw: &[OsString]) -> i32 {
    let args = match str_args(raw) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 2;
        }
    };
    let Some(sub) = args.first().map(String::as_str) else {
        print!("{PROFILE_HELP}");
        return 0;
    };
    match sub {
        "help" | "--help" | "-h" => {
            print!("{PROFILE_HELP}");
            0
        }
        "ls" | "list" => profile_ls(store, &args[1..]),
        "use" => profile_use(store, &args[1..]).unwrap_or_else(|e| {
            eprintln!("instaade: {e}");
            2
        }),
        "add" => profile_add(store, &args[1..]),
        "login" => profile_login(store, &args[1..]),
        "path" => profile_path(store, &args[1..]),
        "rm" | "remove" => profile_rm(store, &args[1..]),
        other => {
            eprintln!("instaade: unknown profile command '{other}'\n\n{PROFILE_HELP}");
            2
        }
    }
}

fn profile_ls(store: &Store, args: &[String]) -> i32 {
    let mut json_out = false;
    let mut refresh = false;
    for a in args {
        match a.as_str() {
            "--json" => json_out = true,
            "--refresh" => refresh = true,
            other => {
                eprintln!("instaade: unknown flag '{other}' for profile ls");
                return 2;
            }
        }
    }
    let mut map = match store.read_profiles() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 1;
        }
    };

    let mut rows = Vec::with_capacity(map.len());
    for (name, meta) in map.iter_mut() {
        if refresh && let Some(info) = store.whoami(Some(name)) {
            meta.email = info.email;
            meta.user_id = info.user_id;
        }
        rows.push(serde_json::json!({
            "name": name,
            "email": meta.email,
            "userId": meta.user_id,
            "signedIn": store.is_signed_in(name),
            "xdgHome": store.xdg_home(name).to_string_lossy(),
        }));
    }
    if refresh
        && let Err(e) = store.update_profiles(|latest| {
            for (name, value) in &map {
                if let Some(entry) = latest.get_mut(name)
                    && entry.created_at == value.created_at
                {
                    *entry = value.clone();
                }
            }
            Ok(())
        })
    {
        eprintln!("instaade: warning: {e}")
    }
    if json_out {
        match serde_json::to_string_pretty(&rows) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("instaade: could not serialize profile list: {e}");
                return 1;
            }
        }
    } else if rows.is_empty() {
        println!("no profiles yet (add one with: instaade profile login <name>)");
    } else {
        println!("{:<26}  {:<30}  SIGNED IN", "NAME", "EMAIL");
        for r in &rows {
            let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let email = r.get("email").and_then(|v| v.as_str()).unwrap_or("-");
            let signed = if r.get("signedIn").and_then(|v| v.as_bool()).unwrap_or(false) {
                "yes"
            } else {
                "no"
            };
            println!("{name:<26}  {email:<30}  {signed}");
        }
    }
    0
}

fn profile_add(store: &Store, args: &[String]) -> i32 {
    if args.len() != 1 {
        eprintln!("instaade: usage: instaade profile add <name>");
        return 2;
    }
    let name = &args[0];
    if let Err(e) = store.ensure_entry(name) {
        eprintln!("instaade: {e}");
        return 2;
    }
    println!(
        "profile '{name}' ready (XDG_CONFIG_HOME={})\nSign in with: instaade --profile {name} login",
        store.xdg_home(name).display()
    );
    0
}

fn profile_login(store: &Store, args: &[String]) -> i32 {
    let Some(name) = args.first() else {
        eprintln!("instaade: usage: instaade profile login <name> [login flags...]");
        return 2;
    };
    if let Err(e) = store.ensure_entry(name) {
        eprintln!("instaade: {e}");
        return 2;
    }
    if is_self_bin(&store.bin) {
        eprintln!("instaade: INSTAADE_INSTABOX_BIN points to instaade itself");
        return 2;
    }
    let mut cmd = store.base_command(Some(name));
    cmd.arg("login")
        .args(&args[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("instaade: could not run instabox login: {e}");
            return 1;
        }
    };
    if !status.success() {
        return exit_status_code(&status);
    }
    if let Err(e) = store.record_whoami(name) {
        eprintln!("instaade: warning: could not save profile metadata: {e}");
    }
    0
}

fn profile_path(store: &Store, args: &[String]) -> i32 {
    if args.len() != 1 {
        eprintln!("instaade: usage: instaade profile path <name>");
        return 2;
    }
    if let Err(e) = validate_name(&args[0]) {
        eprintln!("instaade: {e}");
        return 2;
    }
    println!("{}", store.xdg_home(&args[0]).display());
    0
}

fn profile_rm(store: &Store, args: &[String]) -> i32 {
    if args.len() != 1 {
        eprintln!("instaade: usage: instaade profile rm <name>");
        return 2;
    }
    let name = &args[0];
    if let Err(e) = validate_name(name) {
        eprintln!("instaade: {e}");
        return 2;
    }
    let removed = match store.update_profiles(|map| Ok(map.remove(name).is_some())) {
        Ok(removed) => removed,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 1;
        }
    };
    if removed {
        if store
            .selected()
            .is_ok_and(|s| s.as_deref() == Some(name.as_str()))
            && let Err(e) = store.select(None)
        {
            eprintln!("instaade: warning: {e}");
        }
        println!(
            "removed profile '{name}' from profiles.json; its folder was left untouched: {}",
            store.xdg_home(name).display()
        );
    } else {
        println!("profile '{name}' is not in profiles.json (nothing changed on disk)");
    }
    0
}
