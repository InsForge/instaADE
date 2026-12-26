use std::process::Command;

use anyhow::{Context, Result, ensure};

use crate::Repository;

fn git(args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .output()
        .context("cannot run git")?;
    ensure!(output.status.success(), "git {} failed", args[0]);
    let mut value =
        String::from_utf8(output.stdout).map_err(|_| anyhow::anyhow!("invalid git output"))?;
    if value.ends_with('\n') {
        value.pop();
    }
    Ok(value)
}

pub fn validate_branch(name: &str) -> Result<()> {
    ensure!(
        git(&["check-ref-format", "--branch", name])? == name,
        "invalid default branch"
    );
    Ok(())
}

fn verify_origin(repo: &Repository) -> Result<()> {
    ensure!(
        git(&["rev-parse", "--is-inside-work-tree", "--show-prefix"])? == "true\n",
        "expected the checkout root"
    );
    ensure!(
        git(&["config", "--get-all", "remote.origin.url"])? == repo.origin
            && git(&["remote", "get-url", "--all", "origin"])? == repo.origin
            && git(&["remote", "get-url", "--push", "--all", "origin"])? == repo.origin,
        "unexpected repository origin"
    );
    Ok(())
}

pub fn verify(repo: &Repository, branch: &str, first: bool) -> Result<()> {
    verify_origin(repo)?;
    let head = git(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    if first {
        let base = &repo.default_branch;
        ensure!(
            git(&["symbolic-ref", "HEAD"])? == format!("refs/heads/{base}")
                && git(&[
                    "show-ref",
                    "--verify",
                    "--hash",
                    &format!("refs/remotes/origin/{base}")
                ])? == head,
            "expected the default branch at its tracked commit"
        );
        ensure!(
            git(&[
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=none"
            ])?
            .is_empty(),
            "checkout is dirty"
        );
        git(&["switch", "--no-track", "-c", branch])?;
        verify_origin(repo)?;
    }
    ensure!(
        git(&["symbolic-ref", "HEAD"])? == format!("refs/heads/{branch}"),
        "unexpected workspace branch"
    );
    Ok(())
}
