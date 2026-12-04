//! Bringing a GitHub repo to a sandbox: the repos GitHub's CLI (`gh`) lists there, the names
//! InstaADE takes, and what is in the folder a repo clones to. A repo's name ends up in a git
//! URL and a path on the sandbox, so only a name of GitHub's own form passes
//! (`RepoName::parse`). The token stays on the sandbox, in gh's own config: InstaADE never
//! reads, logs, stores or sends it.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::api::{Client, ExecRequest, ExecResult};
use crate::github::{NO_GH, SIGNED_OUT};

/// Where a repo clones to on the sandbox: `PARENT_DIR/<repo name>`.
pub const PARENT_DIR: &str = "/data/home";

const EXEC_TIMEOUT_SECS: u32 = 30;

/// The repos `list` asks GitHub for: the 100 the user updated last, of their own, those they
/// work on and those of their organizations.
const REPOS_API: &str =
    "user/repos?sort=updated&per_page=100&affiliation=owner,collaborator,organization_member";

/// A repo on GitHub, `owner/name`, in GitHub's own form:
/// - the owner has 1 to 39 ASCII letters, digits and `-`, and starts with a letter or digit
/// - the name has 1 to 100 ASCII letters, digits, `.`, `-` and `_`, does not start with `-`,
///   is not `.` or `..`, and does not end with `.git`
///
/// So it holds nothing a shell, a URL or the CLI's options read, and the clone's folder is one
/// plain name under `PARENT_DIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoName {
    owner: String,
    name: String,
}

impl RepoName {
    /// The repo the user typed or pasted: `owner/repo`, or `https://github.com/owner/repo` with
    /// an optional `.git` and an optional trailing `/`. Nothing else passes: no other host,
    /// scheme, port, user, path, query or fragment, and no `ssh`, `git@`, `ext::` or `file`
    /// address. Spaces around it, as a paste brings, do not count.
    pub fn parse(text: &str) -> Option<RepoName> {
        let text = text.trim();
        match text.strip_prefix("https://github.com/") {
            Some(rest) => Self::of_url_path(rest),
            None => Self::of_path(text),
        }
    }

    /// The repo a git remote or Paradev's project names: an `https://github.com/`,
    /// `ssh://git@github.com/` or `git@github.com:` address of it, with an optional `.git` and
    /// trailing `/`. A bare `owner/repo` is a folder to git, so it is no repo here.
    pub fn from_remote(url: &str) -> Option<RepoName> {
        let url = url.trim();
        [
            "https://github.com/",
            "ssh://git@github.com/",
            "git@github.com:",
        ]
        .iter()
        .find_map(|p| url.strip_prefix(p))
        .and_then(Self::of_url_path)
    }

    fn of_url_path(rest: &str) -> Option<RepoName> {
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        Self::of_path(rest.strip_suffix(".git").unwrap_or(rest))
    }

    fn of_path(path: &str) -> Option<RepoName> {
        let (owner, name) = path.split_once('/')?;
        let owner_ok = (1..=39).contains(&owner.len())
            && owner.as_bytes()[0].is_ascii_alphanumeric()
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let name_ok = (1..=100).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            && !name.starts_with('-')
            && name != "."
            && name != ".."
            && !name.to_ascii_lowercase().ends_with(".git");
        (owner_ok && name_ok).then(|| RepoName {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    /// `owner/name`.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The URL git clones it from.
    pub fn clone_url(&self) -> String {
        format!("https://github.com/{}/{}.git", self.owner, self.name)
    }

    /// The folder it clones to on the sandbox.
    pub fn folder(&self) -> String {
        format!("{PARENT_DIR}/{}", self.name)
    }

    /// The same repo: GitHub does not tell names apart by case.
    pub fn same(&self, other: &RepoName) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }
}

impl std::fmt::Display for RepoName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// A repo the user can open, as GitHub's CLI on the sandbox lists it (`list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoView {
    /// `owner/name`, in the form `RepoName::parse` takes.
    pub full_name: String,
    pub private: bool,
    pub fork: bool,
    /// When GitHub last saw it change, such as `2026-11-30T22:47:30Z`.
    pub updated_at: String,
}

/// A row of what `list_command` prints: GitHub's own field names.
#[derive(Deserialize)]
struct Row {
    full_name: String,
    private: bool,
    fork: bool,
    updated_at: String,
}

/// What GitHub's CLI on the sandbox said when asked for the user's repos (`list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    /// The sandbox has no gh.
    Missing,
    /// gh is not signed in to github.com.
    SignedOut,
    /// `login`: the account gh uses, when its config names one. `repos`: the newest first.
    Repos {
        login: Option<String>,
        repos: Vec<RepoView>,
    },
}

/// Exits `NO_GH` without gh and `SIGNED_OUT` when it is not signed in. Else it prints the
/// login gh uses on the first line, then the repos with only the fields InstaADE shows.
fn list_command() -> String {
    format!(
        "command -v gh >/dev/null 2>&1 || exit {NO_GH}\n\
         gh auth status --hostname github.com >/dev/null 2>&1 || exit {SIGNED_OUT}\n\
         printf 'login=%s\\n' \"$(gh config get --host github.com user 2>/dev/null)\"\n\
         GH_NO_UPDATE_NOTIFIER=1 NO_COLOR=1 gh api --hostname github.com '{REPOS_API}' \
         --jq '[.[] | {{full_name, private, fork, updated_at}}]'"
    )
}

/// The user's repos, as GitHub's CLI on running sandbox `id` lists them. One exec, which only
/// reads: call it when the user asks, never on a timer.
pub async fn list(client: &Client, id: &str) -> Result<Listed> {
    let req = ExecRequest {
        cmd: list_command(),
        timeout_seconds: Some(EXEC_TIMEOUT_SECS),
        ..Default::default()
    };
    parse_list(&client.exec(id, &req).await?)
}

fn parse_list(r: &ExecResult) -> Result<Listed> {
    if r.timed_out {
        bail!("GitHub did not answer within {EXEC_TIMEOUT_SECS} seconds");
    }
    match r.exit_code {
        NO_GH => return Ok(Listed::Missing),
        SIGNED_OUT => return Ok(Listed::SignedOut),
        0 => {}
        code => {
            let line = r
                .stderr
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .map(|l| l.chars().take(200).collect::<String>());
            match line {
                Some(line) => bail!("{}", line.trim_end_matches('.')),
                None => bail!("gh exited with {code}"),
            }
        }
    }
    let (first, rest) = r.stdout.split_once('\n').unwrap_or((&r.stdout, ""));
    let login = first
        .strip_prefix("login=")
        .context("gh answered in a form InstaADE does not know")?
        .trim();
    let rows: Vec<Row> = serde_json::from_str(rest.trim())
        .context("gh answered in a form InstaADE does not know")?;
    let repos = rows
        .into_iter()
        // A name InstaADE would not clone is not offered.
        .filter(|r| RepoName::parse(&r.full_name).is_some())
        .map(|r| RepoView {
            full_name: r.full_name,
            private: r.private,
            fork: r.fork,
            updated_at: r.updated_at,
        })
        .collect();
    Ok(Listed::Repos {
        login: (!login.is_empty()).then(|| login.to_string()),
        repos,
    })
}

/// What is at a repo's folder on the sandbox (`folder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// Nothing: the repo can clone there.
    Absent,
    /// A git repo of its own (not a folder inside another), whose `origin` is that repo.
    Same,
    /// Anything else: a file, a link, a folder that is no git repo, or one of another repo.
    Other,
}

/// Prints `folder=absent`, `folder=other`, or `folder=git` and the line `origin=<its URL>`, for
/// the folder of `repo` under `parent`. It only reads. The name is plain (`RepoName`), so it
/// goes in single quotes as it is.
fn folder_command_in(parent: &str, repo: &RepoName) -> String {
    format!(
        "d='{parent}/{name}'\n\
         if [ ! -e \"$d\" ] && [ ! -L \"$d\" ]; then echo folder=absent; exit 0; fi\n\
         if [ -L \"$d\" ] || [ ! -d \"$d\" ]; then echo folder=other; exit 0; fi\n\
         real=$(cd \"$d\" && pwd -P) || {{ echo folder=other; exit 0; }}\n\
         top=$(git -C \"$d\" rev-parse --show-toplevel 2>/dev/null)\n\
         if [ -z \"$top\" ] || [ \"$top\" != \"$real\" ]; then echo folder=other; exit 0; fi\n\
         echo folder=git\n\
         echo \"origin=$(git -C \"$d\" remote get-url origin 2>/dev/null)\"",
        name = repo.name()
    )
}

/// What is at `repo`'s folder on running sandbox `id`. One exec, which only reads.
pub async fn folder(client: &Client, id: &str, repo: &RepoName) -> Result<Folder> {
    let req = ExecRequest {
        cmd: folder_command_in(PARENT_DIR, repo),
        timeout_seconds: Some(EXEC_TIMEOUT_SECS),
        ..Default::default()
    };
    let r = client.exec(id, &req).await?;
    if r.timed_out || r.exit_code != 0 {
        bail!(
            "could not look at {} on the sandbox (exit {})",
            repo.folder(),
            r.exit_code
        );
    }
    parse_folder(&r.stdout, repo)
}

fn parse_folder(out: &str, repo: &RepoName) -> Result<Folder> {
    let value = |key: &str| {
        out.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim())
    };
    match value("folder") {
        Some("absent") => Ok(Folder::Absent),
        Some("other") => Ok(Folder::Other),
        Some("git") => {
            let same = value("origin")
                .and_then(RepoName::from_remote)
                .is_some_and(|o| o.same(repo));
            Ok(if same { Folder::Same } else { Folder::Other })
        }
        _ => bail!("the sandbox answered in a form InstaADE does not know"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Option<String> {
        RepoName::parse(text).map(|r| r.full_name())
    }

    #[test]
    fn only_a_github_repo_in_its_own_form_is_taken() {
        for (text, want) in [
            ("InsForge/instaADE", "InsForge/instaADE"),
            ("https://github.com/InsForge/instaADE", "InsForge/instaADE"),
            (
                "https://github.com/InsForge/instaADE.git",
                "InsForge/instaADE",
            ),
            ("https://github.com/InsForge/instaADE/", "InsForge/instaADE"),
            (
                "  https://github.com/octocat/Hello-World.git\n",
                "octocat/Hello-World",
            ),
            ("octocat/.github", "octocat/.github"),
            ("a-b/c_d.e", "a-b/c_d.e"),
        ] {
            assert_eq!(name(text).as_deref(), Some(want), "{text}");
        }
        for text in [
            "",
            "InsForge",
            "InsForge/",
            "/instaADE",
            "InsForge/instaADE/tree/main",
            "InsForge/insta ADE",
            "-x/repo",
            "owner/-repo",
            "owner/.",
            "owner/..",
            "owner/repo.git",
            "own_er/repo",
            "owner/re$po",
            "owner/re'po",
            "owner/repo;rm",
            "github.com/InsForge/instaADE",
            "http://github.com/InsForge/instaADE",
            "https://www.github.com/InsForge/instaADE",
            "https://gitlab.com/InsForge/instaADE",
            "https://github.com:443/InsForge/instaADE",
            "https://user@github.com/InsForge/instaADE",
            "https://github.com/InsForge/instaADE?x=1",
            "https://github.com/InsForge/instaADE#readme",
            "https://github.com/InsForge/instaADE.git/.git",
            "HTTPS://github.com/InsForge/instaADE",
            "git@github.com:InsForge/instaADE.git",
            "ssh://git@github.com/InsForge/instaADE.git",
            "ext::sh -c touch% /tmp/x",
            "file:///data/home/repo",
            "../../etc/passwd",
            "owner/repo\nx",
        ] {
            assert_eq!(name(text), None, "{text:?}");
        }
        let long_owner = format!("{}/r", "a".repeat(40));
        assert_eq!(name(&long_owner), None);
        let long_name = format!("o/{}", "a".repeat(101));
        assert_eq!(name(&long_name), None);
        assert!(name(&format!("{}/{}", "a".repeat(39), "b".repeat(100))).is_some());
    }

    #[test]
    fn a_repo_gives_its_clone_url_and_folder() {
        let r = RepoName::parse("octocat/Hello-World").unwrap();
        assert_eq!(r.clone_url(), "https://github.com/octocat/Hello-World.git");
        assert_eq!(r.folder(), "/data/home/Hello-World");
        assert_eq!(r.name(), "Hello-World");
        assert_eq!(r.to_string(), "octocat/Hello-World");
    }

    #[test]
    fn a_remote_names_the_same_repo_whatever_its_form_and_case() {
        let r = RepoName::parse("octocat/Hello-World").unwrap();
        for url in [
            "https://github.com/octocat/Hello-World.git",
            "https://github.com/octocat/Hello-World",
            "https://github.com/OctoCat/hello-world/",
            "git@github.com:octocat/Hello-World.git",
            "ssh://git@github.com/octocat/Hello-World.git",
        ] {
            assert!(
                RepoName::from_remote(url).is_some_and(|o| o.same(&r)),
                "{url}"
            );
        }
        for url in [
            "octocat/Hello-World",
            "https://gitlab.com/octocat/Hello-World.git",
            "https://github.com/octocat/Other.git",
            "/data/home/Hello-World",
            "",
        ] {
            assert!(
                !RepoName::from_remote(url).is_some_and(|o| o.same(&r)),
                "{url}"
            );
        }
    }

    fn exec(stdout: &str, stderr: &str, code: i32) -> ExecResult {
        ExecResult {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit_code: code,
            timed_out: false,
        }
    }

    #[test]
    fn the_list_reads_the_login_and_the_repos_gh_printed() {
        // The form Paradev's test sandbox printed with the real gh, cut to three rows.
        let out = "login=octocat\n[{\"fork\":true,\"full_name\":\"octocat/Paradev\",\"private\":false,\"updated_at\":\"2026-11-30T22:47:30Z\"},{\"fork\":false,\"full_name\":\"InsForge/mac-runner-bench\",\"private\":true,\"updated_at\":\"2026-11-28T18:42:47Z\"},{\"fork\":false,\"full_name\":\"odd/na me\",\"private\":false,\"updated_at\":\"2026-11-01T00:00:00Z\"}]\n";
        let Listed::Repos { login, repos } = parse_list(&exec(out, "", 0)).unwrap() else {
            panic!("no repos");
        };
        assert_eq!(login.as_deref(), Some("octocat"));
        // A name InstaADE would not clone is left out.
        assert_eq!(
            repos,
            [
                RepoView {
                    full_name: "octocat/Paradev".into(),
                    private: false,
                    fork: true,
                    updated_at: "2026-11-30T22:47:30Z".into(),
                },
                RepoView {
                    full_name: "InsForge/mac-runner-bench".into(),
                    private: true,
                    fork: false,
                    updated_at: "2026-11-28T18:42:47Z".into(),
                },
            ]
        );
        assert_eq!(
            parse_list(&exec("login=\n[]\n", "", 0)).unwrap(),
            Listed::Repos {
                login: None,
                repos: vec![]
            }
        );
        assert_eq!(parse_list(&exec("", "", NO_GH)).unwrap(), Listed::Missing);
        assert_eq!(
            parse_list(&exec("", "", SIGNED_OUT)).unwrap(),
            Listed::SignedOut
        );
        let failed = parse_list(&exec(
            "login=octocat\n",
            "HTTP 502: Bad Gateway (https://api.github.com/user/repos)\n",
            1,
        ))
        .unwrap_err();
        assert_eq!(
            failed.to_string(),
            "HTTP 502: Bad Gateway (https://api.github.com/user/repos)"
        );
        assert!(parse_list(&exec("[]", "", 0)).is_err(), "no login line");
        assert!(parse_list(&exec("login=x\n{}", "", 0)).is_err(), "no list");
        let mut slow = exec("", "", -1);
        slow.timed_out = true;
        assert_eq!(
            parse_list(&slow).unwrap_err().to_string(),
            "GitHub did not answer within 30 seconds"
        );
    }

    /// The list command with a stub `gh`, alone on PATH: it asks GitHub's API for the repos
    /// the brief names, keeps four fields, and says when gh is missing or signed out.
    #[cfg(unix)]
    #[test]
    fn the_list_command_asks_for_the_newest_repos_with_four_fields() {
        use std::os::unix::fs::PermissionsExt;
        let run = |gh: Option<&str>| {
            let dir = tempfile::tempdir().unwrap();
            if let Some(body) = gh {
                let f = dir.path().join("gh");
                std::fs::write(&f, body).unwrap();
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(list_command())
                .env("PATH", dir.path())
                .env("HOME", dir.path())
                .output()
                .unwrap();
            ExecResult {
                stdout: String::from_utf8(out.stdout).unwrap(),
                stderr: String::from_utf8(out.stderr).unwrap(),
                exit_code: out.status.code().unwrap(),
                timed_out: false,
            }
        };
        assert_eq!(parse_list(&run(None)).unwrap(), Listed::Missing);
        let out = "#!/bin/sh\n[ \"$1 $2\" = \"auth status\" ] && exit 1\nexit 0\n";
        assert_eq!(parse_list(&run(Some(out))).unwrap(), Listed::SignedOut);
        // The stub prints its arguments as the one repo's name, so the test sees them.
        let signed_in = r#"#!/bin/sh
case "$1 $2" in
"auth status") exit 0 ;;
"config get") echo octocat; exit 0 ;;
"api --hostname")
  [ "$3" = github.com ] || exit 9
  [ "$4" = 'user/repos?sort=updated&per_page=100&affiliation=owner,collaborator,organization_member' ] || exit 8
  [ "$5" = --jq ] || exit 7
  [ "$6" = '[.[] | {full_name, private, fork, updated_at}]' ] || exit 6
  echo '[{"full_name":"octocat/Hello-World","private":false,"fork":false,"updated_at":"2026-11-30T00:00:00Z"}]'
  exit 0 ;;
esac
exit 3
"#;
        let r = run(Some(signed_in));
        assert_eq!(r.exit_code, 0, "{r:?}");
        assert_eq!(
            parse_list(&r).unwrap(),
            Listed::Repos {
                login: Some("octocat".into()),
                repos: vec![RepoView {
                    full_name: "octocat/Hello-World".into(),
                    private: false,
                    fork: false,
                    updated_at: "2026-11-30T00:00:00Z".into(),
                }]
            }
        );
    }

    /// The folder check with the real git, in a temporary parent: nothing, a clone of the
    /// repo, a clone of another repo, a plain folder, a file, a link and a folder inside
    /// another repo.
    #[cfg(unix)]
    #[test]
    fn the_folder_check_tells_the_repo_s_own_clone_from_anything_else() {
        let Ok(git) = which::which("git") else {
            eprintln!("git not found: skipped");
            return;
        };
        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let p = parent_path.to_str().unwrap();
        let repo = RepoName::parse("octocat/Hello-World").unwrap();
        let check = |repo: &RepoName| {
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(folder_command_in(p, repo))
                .env("HOME", p)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            parse_folder(&String::from_utf8(out.stdout).unwrap(), repo).unwrap()
        };
        let git_in = |dir: &std::path::Path, args: &[&str]| {
            let s = std::process::Command::new(&git)
                .arg("-C")
                .arg(dir)
                .args(args)
                .env("HOME", p)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(s.status.success(), "{s:?}");
        };
        assert_eq!(check(&repo), Folder::Absent);
        let d = parent_path.join("Hello-World");
        std::fs::create_dir(&d).unwrap();
        assert_eq!(check(&repo), Folder::Other, "a plain folder");
        git_in(&d, &["init", "-q"]);
        assert_eq!(check(&repo), Folder::Other, "a repo with no origin");
        git_in(
            &d,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/octocat/Other.git",
            ],
        );
        assert_eq!(check(&repo), Folder::Other, "another repo");
        git_in(
            &d,
            &[
                "remote",
                "set-url",
                "origin",
                "git@github.com:OctoCat/hello-world.git",
            ],
        );
        assert_eq!(check(&repo), Folder::Same);
        // A link to the clone is not the folder itself.
        let link = RepoName::parse("octocat/linked").unwrap();
        std::os::unix::fs::symlink(&d, parent_path.join("linked")).unwrap();
        assert_eq!(check(&link), Folder::Other);
        // A file of that name.
        let file = RepoName::parse("octocat/file").unwrap();
        std::fs::write(parent_path.join("file"), "x").unwrap();
        assert_eq!(check(&file), Folder::Other);
        // A folder inside another repo is not a repo of its own.
        let inner = RepoName::parse("octocat/inner").unwrap();
        let outer = tempfile::tempdir_in(&parent_path).unwrap();
        git_in(outer.path(), &["init", "-q"]);
        git_in(
            outer.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/octocat/inner.git",
            ],
        );
        let nested_parent = outer.path().to_str().unwrap().to_string();
        std::fs::create_dir(outer.path().join("inner")).unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(folder_command_in(&nested_parent, &inner))
            .env("HOME", p)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert_eq!(
            parse_folder(&String::from_utf8(out.stdout).unwrap(), &inner).unwrap(),
            Folder::Other
        );
        assert!(parse_folder("", &repo).is_err());
    }
}
