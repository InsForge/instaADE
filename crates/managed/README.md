# External jobs

Build with `cargo build --locked` in this directory on Linux or macOS. Run
`target/debug/instaade-mirrors show CONFIG PROJECT` to print the project's
job cards as JSON. Use `settle CONFIG PROJECT SOURCE JOB CURSOR` to mark a
card quiet locally. A higher milestone brings it back to attention. If the
saved cursor has changed, refresh before settling.

Use a private, writable directory per account and organization. Keep the
configuration, state and socket under your control. Anyone who can replace
the socket can supply authoritative observations. The command sends no data
to the socket and never calls the job provider.

```json
{
  "schemaVersion": 1,
  "accountId": "a",
  "orgId": "o",
  "mirrors": {
    "sources": [
      {"id":"ci","localSocket":"/run/user/1000/ci.sock","projectIds":["web"],"maxAgeSeconds":90}
    ]
  }
}
```

Omit `mirrors` or `sources` to disable all feeds. Each source needs a unique
ID, a distinct absolute Unix socket path and a positive maximum age in seconds.
Only listed projects are enabled. Keep source IDs stable and never reuse a job
ID within a source and project.

## Adapter protocol

On each connection send one newline-terminated JSON array, at most 1 MiB
including the newline, within two seconds. Each observation names the configured
account, organization and an allowed project. The socket determines the source.
Use Unix seconds for `observedAt` and positive integers for cursor and milestone.

```json
[{"schemaVersion":1,"accountId":"a","orgId":"o","projectId":"web","jobId":"42","cursor":3,"milestone":1,"status":"running","observedAt":1767323045}]
```

Advance the cursor for each change, including a new observation time. Increase
the milestone only for a change that deserves attention. Older cursors and
regressing milestones cannot replace a card. Status is display text. Send
`"disposition":"terminal"` at a higher cursor only after confirming final
disposition, including absence of any associated temporary machine when
required. This permanently retires that job ID. Removal never permits cleanup.

`show` reads each enabled source for the requested project once. Invalid,
out-of-scope or future-dated data rejects the whole batch. Failed feeds appear
in `staleSources`. A card is stale when absent from the reply, older than the
configured limit or from a failed feed. An identical replay can confirm the
last observation but never resets its age. Display settled cards quietly even
when stale.

Commands lock the config file and atomically replace `CONFIG.mirrors` beside
it. This file retains observations, settlements and terminal records across
restarts. Removing a project or source hides its records. It does not erase
them. Stop commands before replacing the config. Use a separate config path
for another account or organization.
