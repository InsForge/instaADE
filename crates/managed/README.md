# Workspace links

Use `instaade-links` to look up an issue and change request while a sandbox
is asleep. This standalone command reads local JSON. It never contacts a
forge or starts a sandbox.

Build with `cargo build --locked` in this directory. Keep one operator-owned
configuration file per workspace in a private, writable directory outside
the checkout. Give the workspace a stable root ID across reconnects.

`workspace.json`

```json
{
  "schemaVersion": 1,
  "scope": {"accountId":"a","orgId":"o","projectId":"p","rootId":"w"},
  "repositoryId": "org/repo",
  "links": {"allowedOrigins":["https://forge.example"]}
}
```

A trusted local adapter supplies a complete snapshot on standard input.
It must verify the repository and URLs, use full commit IDs, and timestamp
observations in increasing order at the source. Never include credentials
or signed URLs.

`observation.json`

```json
{
  "scope": {"accountId":"a","orgId":"o","projectId":"p","rootId":"w"},
  "repositoryId": "org/repo",
  "issueId": "7",
  "branch": "fix",
  "changeRequestId": "9",
  "head": "abc1234567890123456789012345678901234567",
  "observedAt": "2026-01-02T03:04:05Z",
  "issueUrl": "https://forge.example/org/repo/issues/7",
  "changeRequestUrl": "https://forge.example/org/repo/pull/9",
  "review": {"commit":"abc1234567890123456789012345678901234567","result":"approved"}
}
```

```sh
target/debug/instaade-links observe workspace.json < observation.json
target/debug/instaade-links show workspace.json
```

Both commands return JSON with `freshness` and `observation`. On successful
`observe`, freshness is `observed` as of `observedAt`. A new snapshot replaces
the previous one in `workspace.json.links`. The optional review
(`approved` or `changesRequested`) survives only for the exact observed head.
If the forge is unavailable, run `show`. It returns `lastKnown` and a null
review, or exits unsuccessfully if no record exists. Neither response grants
permission to clean up a workspace.

The optional project `repositoryId` pins the repository. Without a pin, the
first observation binds it. Use a new configuration path for a different
workspace or repository. The optional URLs are filtered on write and read
by exact HTTPS origin, including port. Omitting `links.allowedOrigins` or
setting it to `[]` disables both URLs and keeps the IDs.
