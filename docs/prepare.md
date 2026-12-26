# Prepare a pinned T3 server without a desktop

Use this command on a Linux host to prepare one existing, running Instabox sandbox. It works after a reboot and does not create, wake or delete machines. Reserve the sandbox for headless use. Desktop T3 setup and headless preparation refuse each other's services.

## Before you start

- Build with stable Rust using `cargo build --release --locked --manifest-path crates/managed/Cargo.toml`. Install `crates/managed/target/release/instabox-managed` in `/usr/local/bin`. No desktop libraries are required.
- Install OpenSSH on the host. Verify the gateway host key independently and provision it in the service user's known_hosts for the gateway host and port. Unknown or changed host keys fail the connection.
- Use a trusted x86-64 Linux guest with systemd, a writable home, /data/workspace, noninteractive sudo, Bash, Node.js 18 or newer, curl, tar, gzip, coreutils, diffutils, flock and ss. The guest account controls the service and its private session. Anyone with access to that account must be trusted.
- Choose a [T3 release](https://github.com/pingdotgg/t3code/releases) supporting DPoP pairing. Independently approve the SHA-256 of the compressed `t3-<version>-linux-x64.tar.gz` asset. Use the exact version without the leading v and replace the digest placeholder below with 64 lowercase hex digits. The port must be between 1 and 65535 and available to the guest user.

## Run once

Store a dedicated write-capable workspace key in /etc/instabox/prepare.key, owned by root with mode 0600. It needs access to read the identity, machine and template records and to issue a short-lived SSH login. Keep it separate from any inventory key.

Save this configuration in /etc/instabox/prepare.json, writable only by the administrator. Replace the account and organization with the decimal userId and org.id returned by /v1/me.

```json
{
  "schemaVersion": 1,
  "accountId": "42",
  "orgId": "example-workspace",
  "credentialRef": "instabox-prepare",
  "guest": {
    "version": "0.1.11-nightly.20261118.4903",
    "artifactDigest": "sha256:<approved digest>",
    "port": 3773
  }
}
```

Run as the service user with systemd supplying the credential. Replace the user and machine ID.

```sh
sudo systemd-run --wait --pipe --collect --uid=operator \
  -p LoadCredential=instabox-prepare:/etc/instabox/prepare.key \
  /usr/local/bin/instabox-managed prepare --config /etc/instabox/prepare.json MACHINE_ID
```

The command checks the account, organization and machine before requesting SSH access. A machine with any `instabox-role` is excluded. On the guest it verifies the archive, enables instaade-managed.service at boot and checks the loopback socket, server identity and authenticated session. It prints a JSON object with machineId, version, port and status on success. Session credentials stay on the guest.

A nonzero exit means readiness could not be confirmed. A lost connection can leave the service running. Retry with the same configuration. To change the pin or port, first confirm the server is idle and stop instaade-managed.service during a maintenance window. Preparation never restarts a running server.
