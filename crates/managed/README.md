# Dispatch a message in a managed Linux guest

Use this command between a trusted router and a local agent adapter. It checks an existing workspace before releasing one UTF-8 message (up to 64 KiB). It does not allocate machines, fetch repositories or start a T3 server. Stock desktop installs are unaffected.

Build with `cargo build --locked --release` in this directory. Run the binary from the workspace root with a dedicated service identity, for example:

```sh
printf '%s' 'Review the introduction' | instaade-managed dispatch /etc/instaade/guest.json manual
```

The operator chooses the file and project. Only stdin comes from the sender. Each guest serves one account, organization and workspace. Use a separate guest file from the router proposed in #144.

```json
{
  "schemaVersion": 1,
  "accountId": "account",
  "orgId": "org",
  "projects": [{"id":"manual","repositoryId":"docs","providerProfileId":"team"}],
  "repositories": [{"id":"docs","origin":"https://example.org/docs.git","defaultBranch":"main"}],
  "providerProfiles": [{"id":"team","kind":"openai","baseUrl":"https://models.example.org/v1","secretRef":"model-key"}]
}
```

Use canonical HTTPS URLs without embedded credentials, query or fragment. Omit repositoryId to leave Git alone. Omit providerProfileId to leave model settings alone. Lists default to empty. The only supported profile uses the OpenAI API with a named systemd credential. Rotate its value under the same name. Changing a binding requires a new workspace.

## Operator responsibilities

- Before first use, refresh the trusted clone and its origin tracking refs. The command compares the local default branch to that local ref, without network access. It requires a clean base and creates an `instaade/<uuid>` branch. Later sends allow commits and unfinished changes on that branch. Keep Git metadata, configuration and checkout ownership trusted. Exclude concurrent edits to Git metadata or workspace bindings during dispatch.
- Set systemd StateDirectory, RuntimeDirectory and, for a required profile, LoadCredential. Use single private directories outside the checkout. Protect the operator file, state and socket from the agent and untrusted users. The service must keep its state across sleeps. Never bake credentials into an image. Load the key at runtime, including on wake.
- STATE_DIRECTORY holds workspace.json with the scope, path, project, repository, branch and profile including the credential name. A directory lock prevents concurrent sends. If interrupted between branch creation and saving state, inspect the checkout and preserve any work before provisioning a fresh workspace. Never erase state to retry.
- Supply a trusted adapter at RUNTIME_DIRECTORY/agent.sock. It must own the agent session, enforce the selected workspace and route for the entire exchange, disable redirects and personal authentication for a required route, and discard credentials after use. Never log frames, persist keys or include live memory in images. The command relies on the adapter's account of its effective settings.

## Adapter protocol

One Unix stream connection per message. Exchange one JSON object per line. Replies have a 64 KiB limit and a 30 second socket inactivity timeout.

1. The command sends the following request. The adapter verifies its workspace and reserves the requested route exclusively. Reply with the same object reflecting the actual settings. A null route means keep existing settings and skip step 2.

   ```json
   {"op":"prepare","workspace":"/srv/manual","route":{"kind":"openai","baseUrl":"https://models.example.org/v1","auth":"credentialOnly"}}
   ```

2. The command reads the current key from CREDENTIALS_DIRECTORY and sends `{"op":"configure","credential":"<key>"}` on every connection. Apply it in memory, even after wake. Confirm the effective workspace, endpoint and authentication mode with the same prepare object. On any failure close the connection.
3. After checking the file and checkout again, the command sends `{"op":"dispatch","text":"Review the introduction"}`. Reply `{"status":"delivered"}` only after acceptance. The command exits zero on confirmation. A lost acknowledgement leaves delivery uncertain. Check the agent before retrying.
