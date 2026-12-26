# Guest integrations

A trusted host can let a build report progress without putting an API key in the sandbox. This Unix library routes calls to local adapters. The desktop app does not start a service or expose a port.

Run the example from this directory. It models one authenticated channel with a 60-second grant, reads one guest request from standard input and prints what a temporary adapter receives.

```sh
echo '{"operation":"reportProgress","message":"building"}' | cargo run --locked --example progress
```

## Host responsibilities

Use one long-lived `Router` per account and organization. Load operator-owned JSON with `Router::from_json`. Missing or empty integration and permission lists allow nothing.

```json
{
  "schemaVersion": 1,
  "integrations": [{
    "id": "build",
    "localSocket": "/run/user/1000/build/adapter.sock",
    "allowedProjectIds": ["web"],
    "allowedOperations": ["reportProgress", "reportResult"],
    "requestsPerMinute": 10
  }]
}
```

Use a private directory under operator control for the socket. Guests must have no access to the settings, socket, or any directory where they could replace the endpoint. Keep vendor credentials in the adapter.

1. Authenticate the guest on a private channel. Call `rotate` with the stable allocation slot ID, project ID and authenticated caller. Use a distinct caller identity for each guest session. The host owns these values.
2. Issue a `grant` for one configured integration and operation, with a positive lifetime of at most one hour. Retain the opaque handle on the host for that channel.
3. For each call, pass the channel's authenticated caller, its grant and the guest's bounded JSON bytes to `forward` on a Tokio runtime with I/O and time enabled. Never take the caller or grant from guest JSON.
4. Serialize ownership changes and forwarding through the same router. Revoke before releasing a slot. Rotate before assigning it again, even if the IDs stay the same. A completed rotation or revocation invalidates every earlier grant for that slot.

Settings are immutable. To withdraw policy, stop dispatch and drop the router before loading the replacement. Grants and rolling quotas are in memory. Restarting invalidates all grants and clears the counters. Each integration shares a positive limit across projects, slots and callers for the last 60 seconds. Rotation preserves that history.

## Adapter protocol

| Guest request | Maximum JSON bytes |
| --- | ---: |
| `{"operation":"reportProgress","message":"building"}` with 1–400 characters and some non-whitespace | 4096 |
| `{"operation":"reportResult","success":true}` with a boolean result | 128 |

The router opens one Unix stream per accepted call. Read one newline-terminated JSON object. Discard incomplete frames. A successful call means the entire frame was written to the socket. There is no acknowledgment or automatic retry.

```json
{"integrationId":"build","context":{"allocationId":"slot-1","projectId":"web","caller":"worker"},"request":{"operation":"reportProgress","message":"building"}}
```

Select resources exclusively from the trusted context and enforce the project boundary in the adapter. Treat message text as untrusted display data. Never interpret it as a resource selector or command.
