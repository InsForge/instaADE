import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { githubRepos, toErrorView } from "./api";
import { githubOf } from "./GitHubSignIn";
import { GitHubMark, Spinner } from "./icons";
import type { AppState, GitHubRepo } from "./types";

const OWNER = /^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/;
const NAME = /^[A-Za-z0-9._-]{1,100}$/;

/**
 * The repo the user typed or pasted, as `owner/name`: `owner/name` itself, or
 * `https://github.com/owner/name` with an optional `.git` and trailing `/`. Null for anything
 * else: no other host or scheme, no `git@`, `ssh`, `ext::` or `file` address, nothing after the
 * name. The same rules as the Rust side's `RepoName::parse`, which checks it again.
 */
export function parseRepo(text: string): string | null {
  const t = text.trim();
  let path = t;
  if (t.startsWith("https://github.com/")) {
    path = t.slice("https://github.com/".length);
    if (path.endsWith("/")) path = path.slice(0, -1);
    if (path.endsWith(".git")) path = path.slice(0, -".git".length);
  }
  const parts = path.split("/");
  if (parts.length !== 2) return null;
  const [owner, name] = parts;
  const ok =
    OWNER.test(owner) && NAME.test(name) && !name.startsWith("-") && name !== "." && name !== ".." && !name.toLowerCase().endsWith(".git");
  return ok ? `${owner}/${name}` : null;
}

/** Text that names a repo, not words to search for: it has a `/`, `:`, `@` or `\`, starts with a
 * host, or ends with `.git`. When `parseRepo` refuses it, the picker says so in red. A word with
 * none of these, such as `insta` or `httpie`, is a search. */
export const isRepoShaped = (t: string) =>
  /[/:@\\]/.test(t) || /^(www\.)?github\.com\b/i.test(t) || /\.git$/i.test(t);

/** "Updated 2 hours ago" and the like, from GitHub's time; empty when it cannot be read. */
export function updatedLabel(iso: string, now = Date.now()): string {
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return "";
  const minutes = Math.floor((now - then) / 60_000);
  const count = (n: number, unit: string) => `Updated ${n} ${unit}${n === 1 ? "" : "s"} ago`;
  if (minutes < 1) return "Updated just now";
  if (minutes < 60) return count(minutes, "minute");
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return count(hours, "hour");
  const days = Math.floor(hours / 24);
  if (days < 2) return "Updated yesterday";
  if (days < 30) return count(days, "day");
  if (days < 365) return count(Math.floor(days / 30), "month");
  return count(Math.floor(days / 365), "year");
}

/** A repo to pick: GitHub's mark alone, in the row's text color and the same size in every row,
 * then the name, when it changed, and its tag. */
function Row({ title, line, tag, onPick }: { title: string; line: string; tag: string | null; onPick: () => void }) {
  return (
    <button role="option" aria-selected={false} className="ade-item repo-item" onClick={onPick}>
      <GitHubMark size={16} />
      <span className="ade-item-text">
        <span className="strong">{title}</span>
        {line && <span className="small muted">{line}</span>}
      </span>
      {tag && <span className="tag">{tag}</span>}
    </button>
  );
}

/**
 * Picks the GitHub repo to bring to sandbox `id` in Paradev: the repos gh on the sandbox lists,
 * the newest first, asked for once when the picker opens. The search box filters them, and takes
 * a repo's URL or `owner/name` that the list does not have. A click picks the repo at once
 * (`onPick`, with `owner/name`). A repo reference InstaADE does not take (`isRepoShaped`, refused
 * by `parseRepo`), and a list that fails, show in red, and the box keeps what the user typed.
 */
export default function RepoPicker({ state, id, onPick }: { state: AppState; id: string; onPick: (repo: string) => void }) {
  const [repos, setRepos] = useState<GitHubRepo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const rows = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let live = true;
    // It runs gh on the sandbox, so once, never on a timer.
    githubRepos(id).then(
      (r) => live && setRepos(r),
      (e) => {
        if (!live) return;
        setRepos([]);
        setError(toErrorView(e).message);
      },
    );
    return () => {
      live = false;
    };
  }, [id]);

  const g = githubOf(state, id);
  const login = g?.status === "signedIn" ? g.login : null;
  const text = query.trim();
  const pasted = parseRepo(text);
  // A repo reference InstaADE does not take: red, and no row clones anything.
  const refused = !pasted && isRepoShaped(text);
  const listed = refused ? [] : (repos ?? []);
  const matches = pasted
    ? listed.filter((r) => r.fullName.toLowerCase() === pasted.toLowerCase())
    : listed.filter((r) => r.fullName.toLowerCase().includes(text.toLowerCase()));
  // A repo the list does not have, also while it loads: one row that clones it by its name.
  const extra = pasted && !matches.length ? pasted : null;
  // Only a plain search can match nothing: every other text has a row or a red line.
  const none = repos !== null && !!text && !matches.length && !extra && !refused;

  // Arrow keys move between the search box and the rows. A row that gets the focus scrolls into
  // view inside the list, which shows at most four.
  const options = () => [...(rows.current?.querySelectorAll<HTMLButtonElement>('[role="option"]') ?? [])];
  const focusRow = (row: HTMLButtonElement | undefined) => {
    if (!row) return;
    // Scrolled only as far as the row needs, so the rows stay lined up with the list's edge.
    row.focus({ preventScroll: true });
    row.scrollIntoView?.({ block: "nearest" });
  };
  const onSearchKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "ArrowDown" || !options().length) return;
    e.preventDefault();
    focusRow(options()[0]);
  };
  const onRowsKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const list = options();
    const i = list.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    const to = (row: HTMLButtonElement | undefined) => {
      e.preventDefault();
      focusRow(row);
    };
    if (e.key === "ArrowDown") to(list[Math.min(i + 1, list.length - 1)]);
    else if (e.key === "ArrowUp" && i === 0) {
      e.preventDefault();
      search.current?.focus();
    } else if (e.key === "ArrowUp") to(list[i - 1]);
    else if (e.key === "Home") to(list[0]);
    else if (e.key === "End") to(list[list.length - 1]);
  };

  return (
    <div className="scroll">
      <div className="stack repo-picker">
        <p className="small muted">
          {login ? `Repos you can open as ${login} on GitHub.` : "Repos you can open on GitHub."} InstaADE clones the one you pick into /data/home.
        </p>
        <input
          ref={search}
          className="input"
          type="search"
          aria-label="Search your repos"
          placeholder="Search your repos"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onSearchKey}
        />
        {refused && (
          <p className="small red" role="alert">
            InstaADE clones only GitHub repos. Paste https://github.com/owner/repo, or type owner/repo.
          </p>
        )}
        {error && (
          <p className="small red" role="alert">
            {error}
          </p>
        )}
        {repos === null && (
          <p className="small muted repo-loading" role="status">
            <Spinner />
            Loading your repos…
          </p>
        )}
        {(extra || matches.length > 0) && (
          // The label stays in place, and only the rows scroll.
          <div className="repo-list">
            <span className="ade-menu-label">{extra ? "Not in your list" : "Recently updated"}</span>
            <div ref={rows} role="listbox" aria-label="Your GitHub repos" className="repo-rows" onKeyDown={onRowsKey}>
              {extra ? (
                <Row title={extra} line="Clone it from GitHub" tag={null} onPick={() => onPick(extra)} />
              ) : (
                matches.map((r) => (
                  <Row
                    key={r.fullName}
                    title={r.fullName}
                    line={updatedLabel(r.updatedAt)}
                    tag={r.private ? "Private" : r.fork ? "Fork" : null}
                    onPick={() => onPick(r.fullName)}
                  />
                ))
              )}
            </div>
          </div>
        )}
        {none && <p className="small muted">No repo matches {text}.</p>}
        <p className="small muted">Not listed? Paste a repo URL in the search box.</p>
      </div>
    </div>
  );
}
