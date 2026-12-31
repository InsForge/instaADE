mod listing;
mod profiles;
mod terminal;

use profiles::{Store, exit_status_code, has_bin, is_self_bin, validate_name, validate_selector};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::process::Stdio;
use terminal::clean;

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
  --profile stands before the instabox command or directly after it. Further on,
  instaade stops with an error: put -- before a command for the sandbox.
  With --server and a default profile, name the account with --profile.

Profile commands:
  instaade profile login <name> [flags...]  create the profile and run `instabox login [flags...]`
  instaade profile add <name>               create the profile without a sign-in
  instaade profile use <name|@default>      choose the default of instaade
  instaade profile ls [--json] [--refresh]  list profiles; --refresh asks `instabox whoami`
  instaade profile path <name>              print the XDG_CONFIG_HOME of a profile
  instaade profile rm <name>                forget the name; the folder with its sign-in
                                            and SSH keys stays, and the same name finds it

A profile does not reach into files that instabox writes for other programs: use
`instaade --profile <name> mcp start` in an MCP client, not `mcp init`, and refresh
a certificate of `ssh-config` with `instaade --profile <name> ssh-cert <sandbox>`.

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
    // A closed pipe, as with `instaade ls --all | head -1`, ends the program without a panic.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    std::process::exit(run(args));
}

/// The flags instabox takes before a command. The first two are followed by a value.
const GLOBAL_FLAGS: [&str; 7] = [
    "server",
    "ca-cert",
    "insecure-skip-verify",
    "quiet",
    "version",
    "help",
    "h",
];
const WITH_VALUE: usize = 2;

/// The name of a flag, as instabox reads it: with one dash or two, with or without `=value`.
fn flag_name(arg: &str) -> Option<&str> {
    let name = arg.strip_prefix('-')?;
    let name = name.strip_prefix('-').unwrap_or(name);
    name.split('=').next().filter(|n| !n.is_empty())
}

struct Parsed {
    profile: Option<String>,
    /// The arguments for instabox, without `--profile`.
    rest: Vec<OsString>,
    /// Where the command stands in `rest`. None: flags alone.
    command: Option<usize>,
}

/// Takes `--profile` out of the arguments and finds the command.
/// `--profile` counts only before the command or directly after it: further on, it may belong to
/// a command for the sandbox, so it stops with an error and is never guessed.
fn extract_profile(args: Vec<OsString>) -> Result<Parsed, String> {
    let mut profile: Option<String> = None;
    let mut rest: Vec<OsString> = Vec::with_capacity(args.len());
    let mut command: Option<usize> = None;
    // The next argument is the value of a global flag, so it is not the command.
    let mut value_next = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg.as_os_str() == OsStr::new("--") {
            // instabox reads `-- logout` as `logout`: that must not pass as no command.
            if command.is_none() {
                return Err("write the instabox command before --".into());
            }
            rest.push(arg);
            rest.extend(args.by_ref());
            break;
        }
        let text = arg.to_str().unwrap_or("");
        let is_profile = flag_name(text) == Some("profile");
        let value = if is_profile && !text.contains('=') {
            Some(
                args.next()
                    .ok_or("--profile needs a name")?
                    .into_string()
                    .map_err(|_| "profile name must be valid UTF-8")?,
            )
        } else if is_profile {
            text.split_once('=').map(|(_, name)| name.to_string())
        } else {
            None
        };
        if let Some(name) = value {
            if command.is_some_and(|at| rest.len() > at + 1) {
                return Err(
                    "write --profile before the instabox command. If it is for a command in the sandbox, put -- before that command."
                        .into(),
                );
            }
            if profile.is_some() {
                return Err("--profile given more than once".into());
            }
            validate_selector(&name)?;
            profile = Some(name);
            continue;
        }
        if value_next {
            value_next = false;
        } else if command.is_none() {
            if text.starts_with('-') {
                // An unknown flag could take the command for its value.
                let Some(at) = flag_name(text)
                    .and_then(|name| GLOBAL_FLAGS.iter().position(|known| *known == name))
                else {
                    return Err(format!("unknown flag {text} before the command"));
                };
                value_next = at < WITH_VALUE && !text.contains('=');
            } else {
                command = Some(rest.len());
            }
        }
        rest.push(arg);
    }
    Ok(Parsed {
        profile,
        rest,
        command,
    })
}

fn env_profile() -> Result<Option<String>, String> {
    let Some(name) = env::var_os("INSTAADE_PROFILE").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let name = name
        .into_string()
        .map_err(|_| "INSTAADE_PROFILE must be valid UTF-8")?;
    validate_selector(&name)?;
    Ok(Some(name))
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
/// None: the arguments are global flags alone, such as `--version`.
fn needs_no_account(command: Option<&str>) -> bool {
    matches!(
        command,
        None | Some("update" | "version" | "help" | "completion" | "skills")
    )
}

/// The arguments before `--`, which instabox and instaade read as their own.
fn own(args: &[OsString]) -> impl Iterator<Item = &str> {
    args.iter()
        .take_while(|a| *a != "--")
        .filter_map(|a| a.to_str())
}

fn dispatch(store: Store, args: Vec<OsString>) -> Result<i32, String> {
    if is_self_bin(&store.bin) {
        return Err("INSTAADE_INSTABOX_BIN points to instaade itself".into());
    }
    let Parsed {
        profile: flag,
        rest,
        command: at,
    } = extract_profile(args)?;
    if rest.is_empty() {
        // The instabox npm launcher reads an empty command as a request to install.
        print!("{START}");
        return Ok(0);
    }
    let word = |i: usize| rest.get(i).and_then(|a| a.to_str()).unwrap_or("");
    let command = at.map(word).unwrap_or("");
    let all = matches!(command, "ls" | "list")
        && own(&rest).any(|a| a == "--all" || a == "--all-profiles");
    if command == "profile" || command == "accounts" || all {
        if flag.is_some() {
            return Err(format!("--profile does not go with `instaade {command}`"));
        }
        if at != Some(0) {
            return Err(format!("write `{command}` first: instaade {command} ..."));
        }
        if command == "profile" {
            return Ok(run_profile_cmd(&store, &rest[1..]));
        }
        if own(&rest).any(|a| matches!(flag_name(a), Some("help" | "h"))) {
            print!("{PROFILE_HELP}");
            return Ok(0);
        }
        return listing::list(&store, &rest[1..], all);
    }
    let explicit = match flag {
        Some(name) => Some(name),
        None => env_profile()?,
    };
    let profile = match explicit {
        Some(name) => Some(name),
        None if needs_no_account(at.map(word)) => None,
        None => {
            let selected = store.selected()?;
            // Which account a command for another server is for, only the user knows.
            if let Some(name) = &selected
                && own(&rest).any(|a| flag_name(a) == Some("server"))
            {
                return Err(format!(
                    "with --server, name the account: --profile {name}, or --profile @default for plain instabox"
                ));
            }
            selected
        }
    };
    let Some(name) = profile.filter(|n| n != "@default") else {
        return Ok(exec_instabox(&store, None, &rest));
    };
    validate_name(&name)?;
    let profiles = store.read_profiles()?;
    store.check_label(&profiles, &name)?;
    if command == "login" && at == Some(0) {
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
    if command == "mcp" && at.is_some_and(|i| own(&rest[i + 1..]).any(|a| a == "init")) {
        return Err(format!(
            "`mcp init` writes a client config that does not keep the profile. Add the command `instaade --profile {name} mcp start` to your client instead."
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
    // `login` passes its flags on to instabox, so only its own place asks for this help.
    if args.get(1).is_some_and(|a| a == "--help" || a == "-h") {
        print!("{PROFILE_HELP}");
        return 0;
    }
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

    if refresh && !has_bin(&store.bin) {
        eprintln!(
            "instaade: could not find {}. Install the instabox CLI from https://instabox.sh",
            store.bin.to_string_lossy()
        );
        return 127;
    }
    let mut rows = Vec::with_capacity(map.len());
    for (name, meta) in map.iter_mut() {
        if refresh
            && store.check_path(name).is_ok()
            && let Some(info) = store.whoami(Some(name))
        {
            meta.email = info.email;
            meta.user_id = info.user_id;
        }
        rows.push(serde_json::json!({
            "name": name,
            "email": meta.email,
            "userId": meta.user_id,
            "signedIn": store.check_path(name).is_ok() && store.is_signed_in(name),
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
            let email = clean(r.get("email").and_then(|v| v.as_str()).unwrap_or("-"));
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
    let next = if store.is_signed_in(name) {
        "Its folder was there already and has a sign-in.".to_string()
    } else {
        format!("Sign in with: instaade profile login {name}")
    };
    println!(
        "profile '{name}' ready (XDG_CONFIG_HOME={})\n{next}",
        store.xdg_home(name).display()
    );
    0
}

fn profile_login(store: &Store, args: &[String]) -> i32 {
    let Some(name) = args.first() else {
        eprintln!("instaade: usage: instaade profile login <name> [login flags...]");
        return 2;
    };
    // Help must not create a profile under a name that was only typed to ask.
    if args
        .iter()
        .any(|a| matches!(flag_name(a), Some("help" | "h")))
    {
        print!("{PROFILE_HELP}");
        return 0;
    }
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
            return if e.kind() == io::ErrorKind::NotFound {
                127
            } else {
                1
            };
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
        {
            match store.select(None) {
                Ok(()) => println!(
                    "it was the default: instaade now uses the plain instabox sign-in (@default)"
                ),
                Err(e) => eprintln!("instaade: warning: {e}"),
            }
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
