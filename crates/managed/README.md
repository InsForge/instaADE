# Preview parked sandboxes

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
- Use Unix seconds. Local inventory (including the entire thread tree), provider state and each link verification must be observed since parking and within the past five minutes. Preserve original timestamps on replay. A trusted collector must check the actual forge and supply one current status per fully qualified link. Each link ID must be unique across the machine’s entire thread tree. Only `closed` and `merged` qualify.
- Bind checkout evidence to the exact machine and sleep revision. Cover all worktrees, including untracked files, all unpushed commits and all stashes. A wake invalidates that proof. Omit unknown evidence instead of assuming a clean checkout.
- Include every child recursively in the same shape as `root`. Each thread needs explicit settlement and positive evidence of inactivity, including background jobs. Report unanswered questions separately. Use empty arrays only for confirmed absence of children or links. Omit unknown lists to get a hold.
- A hold is a successful report. Invalid JSON, unsupported fields, invalid configuration and missing, blank or duplicate machine IDs fail the command with no report. The command cannot detect omitted machines, forged data or changes after observation. It has no provider, guest or forge client.
