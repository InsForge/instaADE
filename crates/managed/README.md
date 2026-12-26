# Retiring parked sandboxes

Run `instaade-retire preview CONFIG < evidence.json` with a trusted, complete inventory from one account and organization. The command reads JSON and prints one array in input order. A candidate only passed the checks at the time of the snapshot. Never use this output as authorization to delete anything.

## Try a reopened review

From `crates/managed`, save this as `project.json` in a temporary directory and run the example with `CONFIG` set to that file's path.

```json
{"schemaVersion":1,"accountId":"a","orgId":"o","retention":{"minIdleSeconds":600,"excludedMachineIds":["keep"]}}
```

```sh
now=$(date +%s)
cargo run --quiet --locked -- preview "$CONFIG" <<EOF
[{
  "accountId":"a","orgId":"o","machineId":"web","sleepRevision":7,
  "parkedAt":$((now-900)),"observedAt":$now,"excluded":false,"pendingOperations":false,
  "provider":{"accountId":"a","orgId":"o","machineId":"web",
              "state":"suspended","revision":7,"observedAt":$now},
  "checkout":{"machineId":"web","sleepRevision":7,
              "worktreesClean":true,"allPushed":true,"noStashes":true},
  "root":{"settled":true,"idle":true,"unanswered":false,"children":[],
          "links":[{"id":"example/web#42","state":"open","verifiedAt":$now}]}
}]
EOF
```

```json
[{"machineId":"web","candidate":false,"holds":["root.links[0]: open or unknown status"]}]
```

Change `open` to `merged` in this sample and rerun. The result becomes `"candidate":true` with an empty list of holds. Now change both the local sleep revision and provider revision to 9, leaving the checkout at 7. The old proof no longer counts.

## Evidence contract

- Supply a version 1 configuration. Use nonempty opaque IDs and a positive integer `minIdleSeconds`. The optional exclusion list adds to each owner's `excluded` flag. There is no override.
- Each row represents one local allocation. Use an immutable machine ID, its current positive sleep revision and the time this sleep began. Set `pendingOperations` for any queued delivery, wake or other outstanding operation. Supply the separately observed provider identity, revision and raw state. Only `suspended` with no desired transition qualifies.
- Use Unix seconds. Local inventory (including the entire thread tree), provider state and each link verification must be observed since parking and within the past five minutes. Preserve original timestamps on replay. A trusted collector must check the actual forge and supply one current status per fully qualified link. Only `closed` and `merged` qualify.
- Bind checkout evidence to the exact machine and sleep revision. Cover all worktrees, including untracked files, all unpushed commits and all stashes. A wake invalidates that proof. Omit unknown evidence instead of assuming a clean checkout.
- Include every child recursively in the same shape as `root`. Each thread needs explicit settlement and positive evidence of inactivity, including background jobs. Report unanswered questions separately. Use empty arrays only for confirmed absence of children or links. Omit unknown lists to get a hold.
- A hold is a successful report. Invalid JSON, unsupported fields, invalid configuration and missing, blank or duplicate machine IDs fail the command with no report. The command cannot detect omitted machines, forged data or changes after observation. It has no provider, guest or forge client.

## Apply one decision on Unix

A passing row also has a `sleepRevision` and a `reportId`. The latter is the SHA-256 digest of the parsed machine row serialized by this version of the command, including observation times. Use it as the operation ID. It conveys no authority. Save the original inventory unchanged.

Apply requires a trusted local service. There is no built-in provider adapter. Keep the configuration and one stable, private state directory per installation under operator control, outside guest checkouts. Use a local filesystem with file locking, atomic rename and directory sync. Create the directory with mode 0700 before starting the service. All callers must share it. Protect its ancestors and retain its contents across restarts.

```json
{"schemaVersion":1,"accountId":"a","orgId":"o","retention":{"minIdleSeconds":600,"allowApply":true,"stateDir":"/var/lib/retirement"}}
```

```sh
instaade-retire preview project.json < evidence.json
```

Review the candidate for machine `m1`, sleep revision `7`. To confirm that row, paste its full `reportId` from the preview at the prompt.

```sh
printf 'Report ID for m1 at revision 7: '
IFS= read -r reportId && [ -n "$reportId" ] &&
  instaade-retire apply project.json --confirm "$reportId" m1 7 < evidence.json
```

`allowApply` defaults to false. Disabling it blocks new retirements. You can still check an existing intent for provider absence or replay its receipt using the original report ID, immutable machine ID and sleep revision. A machine name never selects a target. The command locks the account, organization and machine together and checks the original evidence against current settings. Use synchronized clocks. A stale report needs a new preview.

### Adapter contract

Use one Unix stream connection to `retire.sock` inside the directory. Each message is one newline-terminated JSON object. The service is trusted to authenticate the operator, enforce policy, obtain live evidence and control all writers. A socket connection or CLI flag alone proves none of these. Never expose the socket to guests.

Every request has an `action` and the following `scope` (digest shortened here). Every response must echo exactly that scope.

```json
{"action":"authorizeAndFence","scope":{"accountId":"a","orgId":"o","machineId":"m1","sleepRevision":7,"reportId":"803b…"}}
```

1. On `authorizeAndFence`, require an individual approval for this scope from an authorized operator. Acquire the allocation lock, drain and prevent writes including direct SSH, provider wake and replacement, and collect a new machine row under that fence. Recheck every review, including descendants. The local and provider `observedAt` and every `verifiedAt` must be at or after the fence request. Reply with `status` equal to `approvedAndFenced`, `scope`, a nonempty `operatorId` and the row as `evidence`. Close without approval if any guarantee is unavailable. Keep the fence through the operation. Never apply a request after losing the fence or approval, including after a disconnect.
2. The CLI repeats the checks and atomically saves and syncs the intent before sending `deleteAndConfirmAbsence` on that connection. The service must condition deletion on the still-fenced immutable ID and generation, deduplicate by operation ID and check authoritative provider absence in that account and organization. Reply with only `status` equal to `absent` and `scope` after confirmation. An accepted request, missing permission, partial listing or timeout cannot prove absence. Close on uncertainty.
3. After any interruption, repeat the same command. An existing intent allows only `confirmAbsence` for the recorded scope, even after expiry. This is a read-only authenticated provider lookup. Never reissue a delete. If still present, leave pending for manual investigation, including a crash before dispatch. A different report for that machine is refused.
4. The CLI syncs and prints the receipt with `scope`, `operatorId`, `intendedAt` and `absenceConfirmedAt` in Unix seconds. A completed retry prints the saved receipt without contacting the service. Preserve the journal and the original evidence for audit. There is no scheduler or automatic salvage.
