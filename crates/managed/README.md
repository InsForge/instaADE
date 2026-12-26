# Route the first T3 message

Build on Linux with `cargo build --locked --manifest-path crates/managed/Cargo.toml`. This is a local command for clients that share one trusted environment. You need a provider and T3 adapter implementing the socket contract below. The command does not start a network server or connect stock T3 clients.

## Configure one environment

Give a dedicated service user a persistent local `STATE_DIRECTORY` with an absolute path, mode 0700 and trusted ancestors. Keep one directory per account, organization and environment. Every client must use that directory and the same operator-owned JSON file. Replace the file atomically. Keep it outside client control.

```json
{
  "schemaVersion": 1,
  "accountId": "account",
  "orgId": "org",
  "presets": [{
    "id": "small", "name": "Small", "source": "standard",
    "vcpus": 2, "memMiB": 4096, "autoSuspendAfterSeconds": 1800
  }],
  "repositories": ["docs"],
  "server": {
    "projects": [{"id": "manual", "label": "Manual", "presetId": "small", "repositoryId": "docs"}],
    "maxAllocations": 1
  }
}
```

A snapshot source takes the form `{"snapshotId":"image"}`. Repository IDs are optional and must be listed in repositories. For fixed mode replace the entire server object with `{"machineId":"existing"}` and omit projectId from messages. Use a separate state directory when switching modes. Fixed mode skips image resolution and creation.

## Send from two devices

For SSH access, restrict each authorized key to a forced command such as `restrict,command="env STATE_DIRECTORY=/var/lib/instaade /usr/local/bin/instaade-managed route /etc/instaade.json"`. Disable other login methods for that account. Only admit devices trusted to use every project, send to every thread and incur provisioning charges. The router reads one JSON object of at most 64 KiB to EOF.

```sh
echo '{"type":"catalog"}' | ssh -T router
echo '{"type":"message.dispatch","projectId":"manual","threadId":"t1","commandId":"c1","text":"Review the introduction"}' | ssh -T router
echo '{"type":"message.dispatch","projectId":"manual","threadId":"t2","parentThreadId":"t1","commandId":"c2","text":"Check the examples"}' | ssh -T router
```

Catalog reads return project IDs and labels without provisioning. Use stable, environment-wide thread and command IDs. Supply the immediate parent on the first send to each child. A new thread without a parent starts a root. Successful sends return `{"status":"delivered","commandId":"c1"}`. On error retry the identical request. A later send also drains earlier pending messages in reservation order. Changed content needs a fresh command ID.

The router keeps the full queue and receipts in routes.json, including text, to detect conflicting retries. Protect backups and allow space for history. This design rewrites the file per transition and suits small private installations. Never delete or roll back state to retry a send.

## Implement the adapter

Listen on `STATE_DIRECTORY/adapter.sock` as a trusted local Unix stream service. Each connection carries one JSON request followed by a write shutdown. Return one JSON object of at most 64 KiB and close. The read timeout is 60 seconds. Echo the allocation key in every response. Example request after image resolution:

```json
{
  "op":"create", "key":"allocation-uuid", "accountId":"account", "orgId":"org",
  "rootId":"t1", "project":{"id":"manual","label":"Manual","presetId":"small","repositoryId":"docs"},
  "preset":{"id":"small","name":"Small","source":"standard","vcpus":2,"memMiB":4096,"autoSuspendAfterSeconds":1800},
  "imageId":"template-id", "machineId":null, "workspaceId":null, "command":null
}
```

Unknown values are null. In fixed mode project, preset and imageId stay null. The adapter owns provider credentials, account and organization checks, workspace isolation and T3 authentication. Enforce current project approval at the adapter too, including changes while a request is in flight. Never reuse a project or repository ID for another binding. A removed project or changed repository or preset ID blocks queued sends. Existing roots keep their original preset values.

| op | Required behavior and reply fields besides key |
| --- | --- |
| resolve | Check current size, sleep and plan limits. Resolve the standard template or exact ready snapshot. Return status `resolved` and imageId. |
| create | Revalidate limits and pinned image. Create once using key as the provider idempotency key and durable ownership marker. Return status `created` and machineId. |
| lookup | Read only. Verify ownership and exact allocation by key. Return `created` and machineId even if sleeping. Return `notCreated` only for definitive non-creation, or `removed` with machineId for confirmed deletion. An empty inventory or expired key alone proves neither. |
| prepare | Idempotently verify the machine, prepare private T3 and bind the root to its approved workspace. Return `ready`, machineId and workspaceId. |
| dispatch | Verify and wake the bound workspace as needed. Translate command (the send fields without type) to T3, creating the thread if necessary. Deduplicate by commandId. After confirmed acceptance return `delivered`, machineId, workspaceId and commandId. |
| receipt | Check the same command without sending it. Return the same delivery acknowledgement only if confirmed. |

Return status `unknown` on uncertainty. After an interrupted create or dispatch the router uses only lookup or receipt respectively. Unknown outcomes block the queue. Resolve the provider record or delivery receipt before retrying.

Every reserved, creating, active, sleeping or uncertain root counts against maxAllocations (default 1). After external removal run `instaade-managed reconcile CONFIG ROOT_THREAD_ID` locally with the same state directory. This checks by key even if the project is no longer listed. Only definitive non-creation or removal frees the slot. Closed thread IDs stay retired. Reconciliation never deletes machines or sends messages.
