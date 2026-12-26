# Share one prepared T3 guest

Build on Linux with SQLite 3.35 or later using `cargo build --locked --manifest-path crates/managed/Cargo.toml`. The desktop app does not start this service.

## Prepare the connection

Use one service account, one private state directory and one authenticated SSH tunnel per environment. Verify the SSH host key and the guest's account, organization, machine ID, metadata, T3 version and loopback binding during preparation. Forward a Unix socket in a directory owned by the service with mode 0700 to the guest's 127.0.0.1 port 3773. Keep the socket and its parent directories under trusted control. The tunnel must run as the service user.

Supply an operator configuration file such as the following.

```json
{
  "schemaVersion": 1,
  "accountId": "account",
  "orgId": "organization",
  "credentialRef": "prepared-guest",
  "server": {
    "machineId": "machine",
    "environmentId": "environment",
    "loopbackPort": 8080,
    "allowedOrigins": ["https://t3.example.org", "t3code://app"]
  }
}
```

Set `STATE_DIRECTORY` to an absolute directory owned by the service with mode 0700. Use systemd LoadCredential to supply a private JSON file named by `credentialRef` in `CREDENTIALS_DIRECTORY`. The file contains the four matching string IDs, absolute `socket` and `verificationSocket` paths, `version` set to `0.1.13`, numeric `port` set to 3773, the machine's `metadata` object and a dedicated host-only guest session in `bearer`. Keep this file outside the repository. The service trusts the preparer for machine ownership, the guest version and SSH forwarding. Issue a bearer on the guest with `t3 auth session issue --scope orchestration:read --scope orchestration:operate`. The service checks the environment ID, `serverVersion` 0.1.13, `orchestrationProtocolVersion` 2 and authenticated bearer grants before serving, on reconnect and before shell probes. It sends its own bearer over the private tunnel for both HTTP and the WebSocket upgrade. A changed socket or expired upstream session requires refreshing the preparation and restarting the service.

Provide a separate local Unix stream service at `verificationSocket` under the same service UID, in a private directory with mode 0700. This operator-supplied verifier must check the requested identity and the complete live provider port mappings on every request. Return true only if T3 listens on guest loopback and no public mapping reaches it, including through another external port. Never publish a guest port. Return false on uncertainty, incomplete results or provider errors. Keep provider credentials on the host.

Before startup, shell probes and upstream reconnects, the server writes one JSON object and half-closes the stream. The verifier reads to EOF, echoes the fresh nonce in its verdict and closes the stream. The exchange must finish within five seconds. The examples below show the request and response with an abbreviated nonce.

```json
{"accountId":"account","orgId":"organization","machineId":"machine","environmentId":"environment","port":3773,"nonce":"abc"}
```

```json
{"nonce":"abc","private":true}
```

Missing, stale, malformed or negative verdicts block guest access. This check is point-in-time. Keep public forwarding disabled for the lifetime of the guest.

Run `instaade-managed serve CONFIG`. Publish the loopback listener only through authenticated TLS ingress. Preserve the Origin header and WebSocket upgrade. Keep authorization headers, queries and response bodies out of logs. Native clients may omit Origin. List each exact HTTPS browser origin. Include the literal `t3code://app` only for desktop access. Forward OPTIONS requests and preserve the service’s CORS headers. Other origins are refused.

## Pair and revoke

Run `instaade-managed pair CONFIG DEVICE` as the service user with the same state directory. Choose a different device name for each installation. Pass the printed one-use code privately to the client within 15 minutes. The client reads `/.well-known/t3/environment` and posts the standard T3 bootstrap form to `/oauth/token` with these fields.

| Field | Value |
| --- | --- |
| grant_type | urn:ietf:params:oauth:grant-type:token-exchange |
| subject_token_type | urn:t3:params:oauth:token-type:environment-bootstrap |
| requested_token_type | urn:ietf:params:oauth:token-type:access_token |
| subject_token | One-use code |

The [0.1.13 client](https://github.com/pingdotgg/t3code/blob/v0.1.13/packages/client-runtime/src/connection/onboarding.ts) selects bearer pairing because the managed descriptor omits `accessTokenRenewal`. Like the desktop proxy, the listener also accepts a managed bearer under the `DPoP` authorization scheme. This is header compatibility only. The service does not bind tokens to signing keys, verify proofs or renew tokens. Protect them as bearer secrets and pair again on expiry.

Read `/api/auth/session` with the access token to check the session and grants. A successful exchange replaces that device's previous seven-day session. Use its bearer token to POST to `/api/auth/websocket-ticket/rpc`, then connect to `/ws` with `orchestrationProtocol=2` and the one-use `wsTicket` within 60 seconds.

Run `instaade-managed revoke CONFIG DEVICE` to invalidate the device's outstanding code, tickets and session. Revocation prevents new dispatches and wakes the service via `STATE_DIRECTORY/revoke.sock` to close all connections for that device immediately. Reserve this socket path for the service. A command already sent to the guest may still finish.

## Supported operations

Devices share access to the same environment and all its threads. The service supports shell, thread, server config and lifecycle subscriptions, config reads and plain text messages to existing threads. Peer lists are empty. The [0.1.13 dispatch contract](https://github.com/pingdotgg/t3code/blob/v0.1.13/packages/contracts/src/orchestrationV2.ts) uses flat user messages from web or mobile with empty attachments. Only immediate and queued sends are supported. Provider maintenance prompts, sender overrides, scheduling, routing and other guest commands are denied.

After 90 quiet seconds the service checks for active work, closes the guest connection when idle and keeps client subscriptions open. Cached results live in memory. Lifecycle replay starts at welcome. Thread subscriptions request a fresh snapshot in place of cursor-only deltas, so a reconnect with a different cursor can replay the same recording. Other subscription options must match. Cache hits leave the guest connection closed. Sending a message or requesting an uncached result verifies the guest, reopens the connection and restores subscriptions. This includes first visits to a thread and recordings exceeding 1 MiB.

A failed shell probe or unexpected upstream loss clears recordings and closes all device sockets with code 1012. A full request or reply queue closes only the affected socket with code 1012. Clients should reconnect and resubscribe. Check guest state before retrying an interrupted send.
