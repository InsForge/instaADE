# List sandboxes on Linux

`instabox-managed inventory` prints one account's ordinary sandboxes in one organization. It runs once, makes only GET requests to `https://api.instabox.sh` and keeps no cache. It needs neither WebKit nor a desktop session. Desktop installers do not include it.

Build from the repository root with stable Rust and install the binary as root.

```sh
cargo build --locked --release --manifest-path crates/managed/Cargo.toml
sudo install -m 0755 crates/target/release/instabox-managed /usr/local/bin/
```

## Configure a system service

Provision a dedicated workspace key with the minimum permissions needed to read `/v1/me`, `/v1/templates` and `/v1/machines`. Store the key alone in `/etc/instabox/inventory.key`, owned by root with mode `0600`, outside the checkout.

Save this JSON as `/etc/instabox/inventory.json`, writable only by root and readable by the service. Set `accountId` to the decimal string of `userId` and `orgId` to the exact `org.id` from that key's `/v1/me` response.

```json
{
  "schemaVersion": 1,
  "accountId": "42",
  "orgId": "example-workspace",
  "credentialRef": "instabox-inventory"
}
```

All four fields are required. The credential name is fixed. Extra settings, inline keys, paths and symlinked credentials are rejected. The command reads the key only from the service's credentials directory.

Save the following as `/etc/systemd/system/instabox-inventory.service`.

```ini
[Service]
Type=oneshot
DynamicUser=yes
LoadCredential=instabox-inventory:/etc/instabox/inventory.key
ExecStart=/usr/local/bin/instabox-managed inventory --config /etc/instabox/inventory.json
```

Run `sudo systemctl daemon-reload` and `sudo systemctl start instabox-inventory.service`. By default systemd sends stdout to the journal. Limit journal access to people allowed to see sandbox names and IDs.

## Output

A successful run writes one JSON object to stdout after reading every page.

```json
{"accountId":"42","orgId":"example-workspace","machines":[{"id":"m1","name":"build","state":"running"}]}
```

The command requires an exact organization match. Like the desktop, it excludes machines whose template specifies a non-Linux OS or a pool. A machine stays visible if its template is absent from a successful template response. If the template request fails, the command returns no inventory.

The command also excludes every machine with an `instabox-role` metadata key, including Amp providers and orbs. An empty inventory has `"machines":[]`. Invalid settings, missing credentials, a missing or mismatched identity and API failures exit nonzero with a diagnostic on stderr and no inventory on stdout.
