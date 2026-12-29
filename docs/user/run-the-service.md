---
title: Run the service
product: kynes
order: 10
---

Run the Kynes service from its container image, with its state on a volume, so operators can sign in, create their keypairs and sign tokens. The service is the same `kynes` binary as the command line, run as `kynes serve`.

You need:

- Docker, or another container runtime, on the host that runs the service.
- An OpenBao server with a KV version 2 store, where the service keeps operators' private keys: see [Keep operators' keys in OpenBao](keep-keys-in-openbao.md).
- An OpenID Connect provider that puts each operator's handle in a claim: see [Sign operators in with Pocket ID](sign-in-with-pocket-id.md) for the worked example.
- The URL operators will open the service at. Serve it over HTTPS, through your reverse proxy, so session cookies are marked `Secure`. Set `public-url` to exactly that URL: the service accepts authenticated requests that change state only from that origin. Let the proxy keep a request open for at least 40 seconds: an agent that waits for a decision asks Kynes to hold its request for 30. Agents' requests need no such origin; they are [signed with an SSH key](#let-agents-submit-requests), over the public URL and the exact path, query and body. Have the proxy pass those on unchanged, apart from a path prefix of the public URL that it takes off.

## Write the configuration

The service reads `/etc/kynes/server.yml`. Start from [`examples/server.yml`](examples/server.yml); the [configuration reference](configuration.md) lists every setting. This configuration reads the sign-in client secret from a file, and reads the cookie key and the OpenBao credentials from OpenBao and a file:

```yaml
public-url: https://kynes.example.com

oidc:
  issuer-url: https://id.example.com
  client-id: <client-id>
  client-secret:
    file: /run/secrets/kynes-oidc-client-secret

cookie-key:
  vault:
    path: kynes/service
    key: cookie-key

vault:
  address: https://openbao.example.com:8200
  auth:
    mode: approle
    role-id: <role-id>
    secret-id:
      file: /run/secrets/kynes-openbao-secret-id
```

Replace `<client-id>` with the client id your OIDC provider gave Kynes, and `<role-id>` with the OpenBao AppRole's role id.

A secret is never written in the file itself: each names one source, `file`, `command`, `vault` or, for development only, `value`. The service reads each secret when it needs it, so a rotated secret is picked up without a restart. The cookie key signs and encrypts session cookies; changing it signs every operator out.

Every setting that is a single value or a list of strings also has an environment variable and a flag, derived from its path: `oidc.client-id` is `KYNES_OIDC_CLIENT_ID` and `--oidc-client-id`. The environment overrides the file, and a flag overrides both.

The image sets two settings through its environment: `KYNES_STATE_DIR=/data`, so the state is kept on the volume, and `KYNES_LISTEN_ADDRESS=0.0.0.0:8080`, so the service is reachable from outside the container. Because the environment overrides the file, `state-dir` and `listen-address` in the file have no effect in the container; to change either, pass the variable with `-e`.

## Check the configuration

`kynes config validate` checks the file without reading any secret or contacting OpenBao, and names each problem with the setting and where it came from:

```sh
docker run --rm -v "$PWD/server.yml:/etc/kynes/server.yml:ro" ghcr.io/wyrd-company/kynes config validate --mode server
```

It exits `0` when the configuration is valid. `kynes config show --mode server` prints the merged configuration with its defaults and where each value came from, with every inline secret shown as `<redacted>`.

## Start the service

Mount the configuration, the files its secrets name, and a volume for `/data`, which holds the service's database, `kynes.db`. The database contains live tokens. Give only the service user access to the state directory and restrict access to any database backups. The service runs as the image's user `nonroot`, user and group id 65532, so the files its secrets name must be readable by that user.

```sh
docker volume create kynes-data &&
docker run -d --name kynes \
  -p 8080:8080 \
  -v "$PWD/server.yml:/etc/kynes/server.yml:ro" \
  -v "$PWD/secrets:/run/secrets:ro" \
  -v kynes-data:/data \
  ghcr.io/wyrd-company/kynes
```

To keep the state in a directory on the host instead of a volume, give the directory to that user first, then mount it in place of the volume:

```sh
sudo mkdir -p /srv/kynes/data &&
sudo chown 65532:65532 /srv/kynes/data &&
sudo chmod 0700 /srv/kynes/data
```

```sh
  -v /srv/kynes/data:/data \
```

The container runs `kynes serve` as a user that is not root. At start-up the service opens the state directory, reads the cookie key and signs in to OpenBao; when one of them fails, it exits with a message that says why. It prints `listening on` and its address once it is ready, and stops cleanly on an interrupt or terminate signal.

### Restrict an existing state directory

Stop the service and set the state directory mode to `0700`. For a bind mount, apply the ownership and mode commands above to your existing directory. For a named volume, mount it temporarily with a tool that can change the directory mode. Replace `kynes-data` with your volume's name:

```sh
docker run --rm -v kynes-data:/data busybox chmod 0700 /data
```

## Check that it runs

The service answers `/healthz` with `{"status":"ok"}` when both its SQLite database and OpenBao are reachable (returning `503` if either is unavailable), and lists the operators that have a keypair without sign-in:

```sh
curl -fsS https://kynes.example.com/healthz
curl -fsS https://kynes.example.com/api/public/operators
```

The container image also defines a Docker `HEALTHCHECK` that runs `kynes health` against the local listener, so `docker ps` and container orchestrators report its health directly.

Then open the public URL in a browser and sign in, as [Create and revoke a token](create-a-token.md) describes. The command line on agents' machines points at the same URL, as [Install Kynes](install.md#point-it-at-your-service) describes.

## Let agents submit requests

The service accepts requests only from clients that an operator trusts. A client is a place where agents run, such as one workspace or build host. The command line there signs each HTTPS call under `/api/agent/` with an SSH key or OpenSSH user certificate whose private key never leaves that machine or its SSH agent, and the web interface shows the client's name on every request. Until an operator trusts a client, the service accepts no agent request, while agents can still verify and delegate tokens through the public endpoints.

Any signed-in operator manages client trust in the **Clients** tab of the web interface, without needing an operator keypair and without restarting the service. There are two ways:

- **Trust a certificate authority.** Agents sign with OpenSSH user certificates (certificate type 1) issued by an SSH CA, such as [OpenBao's SSH secrets engine](keep-keys-in-openbao.md#set-up-an-ssh-certificate-authority). Each certificate must be within its validity window, carry no critical options (noncritical extensions are ignored), and hold **exactly one** principal matching `^[a-z0-9][a-z0-9_-]{0,62}$`, which becomes the client name shown on requests. In **Clients**, add either the CA's pasted OpenSSH public key or an HTTPS URL that serves one public key line (such as `https://openbao.example.com:8200/v1/ssh/public_key`), and optionally restrict which principals the CA may name. Kynes caches the key locally so ordinary requests make no network call, refreshes URL entries automatically (at most once per minute per CA) when an otherwise valid certificate is signed by an unknown key, and provides a manual **Refresh** action. Trusting a URL lets whoever publishes at that URL replace the CA key. Kynes verifies the URL's HTTPS certificate against the service host's system trust roots (`vault.ca-file` applies only to OpenBao key custody and secrets) and sends no credentials, cookies, proxies or redirects.
- **Approve an individual key.** Someone configures a plain SSH key and runs `kynes enroll` on the client host, as [Install Kynes](install.md#let-its-agents-submit-requests) describes. In **Clients**, under **Individual keys → Pending**, compare the full SHA-256 fingerprint with the one the enrolling host printed, over a separate trusted channel, then approve it with a valid client name (confirming or replacing any proposed label, which is unverified) or reject it to clear the pending entry. A rejected key can enroll again.

Removing a CA or revoking an approved key takes effect immediately, including for an agent waiting on `kynes collect --wait` or `kynes request --wait`, which immediately receives `401` without a result. Past requests and issued tokens stay intact. Revocation is permanent: a revoked key's fingerprint can never enroll or authenticate again, even with a certificate signed by a trusted CA.

The clocks of the service and its clients must agree within 60 seconds, and any reverse proxy in front of the service must preserve the signed request path (apart from stripping a path prefix configured on `public-url`), query string, and raw request body bytes.

## Upgrade

Each release publishes three image tags to GitHub Container Registry: the exact version (`ghcr.io/wyrd-company/kynes:X.Y.Z`), the minor line (`ghcr.io/wyrd-company/kynes:X.Y`), and `ghcr.io/wyrd-company/kynes:latest`. Pin to `:X.Y.Z` for controlled rollouts or `:X.Y` to follow patch releases.

### Decide when to roll back

Keep signing paused through the backup and the trial of the upgraded service. Before stopping it, ask every operator to stop signing tokens and approving token or voucher requests. On the upgraded service, each operator must cancel any voucher that can still issue tokens before the rollback record is taken. In **Vouchers**, open each live voucher, choose **Cancel voucher**, then **Cancel voucher only**. Wait for each cancellation to be confirmed. During the trial, leave voucher creation and approval paused. If the trial requires issuing tokens, give every token a short lifetime, including tokens from any voucher you deliberately test, and never select **No expiry** while rollback is an option.

Restoring the backup restores both its token list and its revocation list:

- A token signed before the backup and revoked afterwards becomes valid again if it is still within its lifetime. Its operator can revoke it again after the restore.
- A token signed after the backup keeps working until it expires, even if it was revoked before the restore. That includes tokens issued through vouchers. These tokens have no entry on the restored service, so they cannot be revoked there. A token without an expiry remains valid indefinitely.

Requests return to their state at the backup. A request pending then becomes **Pending** again if you approved or denied it afterwards. Approving it again signs a second token while the first stays valid and unlisted. Requests submitted afterwards disappear, along with templates, revisions, vouchers and their history created during the trial.

Before you stop the upgraded service, have every operator sign in with their own account, wait for any signatures in progress to finish, and make their own rollback record. In **Requests**, turn on **Show decided requests** and record the label and approval or denial of each request decided since the backup. Choose **View** on that row and record the ID from the last part of the page address. In **Tokens**, record the label, subject and expiry shown on the token's row before revoking it, including when revoking through a voucher. Turn on **Show expired and revoked tokens** to see which tokens were revoked since the backup. Each operator's lists show their own decisions and revocations. Keep the records available during the restore.

Make the decision to keep the upgrade before you resume issuing tokens. If you already issued any during the trial, keep the upgraded database and fix the service in place while any of them still has authority you may need to revoke. If any has no expiry, keep the upgraded database.

### Upgrade the service

Upgrade the service before any agent's CLI. The `0.2.0` `kynes request` command fails against the `0.3.0` service (which removes HTTP Basic authentication on `/api/agent/*`), and the `0.3.0` command fails against a `0.2.0` service. **On every machine, upgrade the `kynes` CLI to `0.3.0` before adding `ssh-identity` to `client.yml`**: a `0.2.0` CLI refuses a `client.yml` containing `ssh-identity`, even for `kynes verify`. Installed `0.2.0` copies of `kynes verify` and `kynes attenuate` keep working against the `0.3.0` service as long as their `client.yml` does not contain `ssh-identity`. If a command fails during the upgrade or rollback, fix the error before continuing.

1. **Prepare an SSH identity for each requesting workspace.** Kynes `0.3.0` rejects `clients` in `server.yml` and removes HTTP Basic authentication on `/api/agent/*`. Decide for each workspace whether it signs with [a certificate from an SSH CA (such as OpenBao's SSH secrets engine) or an individual key enrolled with `kynes enroll`](#let-agents-submit-requests). Keep the existing cookie key and OIDC client secret, and keep the running `0.2.0` `server.yml` untouched until the container is stopped. Keep any `0.2.0` client secrets in OpenBao (`kynes/clients/*`) and workspace `credentials.yml` files until you decide not to roll back.
2. **Stop and back up the old service.** Choose a maintenance window when agents can wait. While the service is stopped, online `kynes verify` exits `3` and tools that require token verification stop. In the directory containing `server.yml`, set the image tags, the container name and the state mount to match your installation. For a bind mount, set `state_mount` to the absolute host directory. Choose a backup directory that does not yet exist. Keep the old image available for rollback and reuse these variables for the commands below.

   ```sh
   old_image=ghcr.io/wyrd-company/kynes:0.2.0
   new_image=ghcr.io/wyrd-company/kynes:0.3.0
   container=kynes
   state_mount=kynes-data
   backup_dir="$PWD/kynes-before-upgrade"

   docker pull "$new_image" &&
   docker stop "$container" &&
   (umask 077 &&
     mkdir "$backup_dir" &&
     cp -p server.yml "$backup_dir/server.yml" &&
     docker run --rm -v "$state_mount:/data:ro" busybox cat /data/kynes.db > "$backup_dir/kynes.db" &&
     test -s "$backup_dir/kynes.db") &&
   echo 'Saved the old configuration and database.'
   ```

   Go on only after you see the last line. If the backup fails, fix the error and use a fresh backup directory on the next attempt. The backup directory is private. The copy preserves the configuration file's mode for when you restore it. Follow [Restrict an existing state directory](#restrict-an-existing-state-directory) before starting the new container.
3. **Configure and start the upgraded service.** While the old service is still stopped, remove `clients` from `server.yml`. The `0.3.0` service refuses `clients` as an unknown setting. If you use a reverse proxy, give it a request timeout of at least 40 seconds and preserve the signed request path (apart from any stripped `public-url` prefix), query string and raw body. Reuse the existing port, secrets mount, and any other Docker options for your installation:

   ```sh
   docker rm "$container" &&
   docker run -d --name "$container" \
     -p 8080:8080 \
     -v "$PWD/server.yml:/etc/kynes/server.yml:ro" \
     -v "$PWD/secrets:/run/secrets:ro" \
     -v "$state_mount:/data" \
     "$new_image"
   ```

   Check [that it runs](#check-that-it-runs). Startup upgrades the SQLite database schema in place (version 4 to version 5), creating empty client-trust tables while preserving operators, tokens, requests and their recorded client names, grant names, templates, revisions and vouchers. Shared client secrets are not converted automatically. A request being signed at shutdown becomes **Interrupted**, and the agent submits a new one. Save any draft text you need outside Kynes, then reload all open Kynes tabs before continuing.
4. **Trust clients, then upgrade and configure requesting workspaces.** Once the upgraded service is healthy, sign in to the web interface, open **Clients**, and register your trusted SSH CA(s). Next, on each requesting workspace, upgrade the `kynes` CLI to `0.3.0` and re-export the bundled skill *first*, before editing `client.yml`. For Homebrew and Claude Code:

   ```sh
   brew upgrade wyrd-company/tools/kynes &&
   kynes skill > ~/.claude/skills/kynes/SKILL.md
   ```

   Then [set `ssh-identity` in `~/.config/kynes/client.yml` and enroll any individual keys that have no CA](install.md#let-its-agents-submit-requests), approving them in **Clients**. Kynes `0.3.0` ignores `credentials.yml` and `KYNES_CREDENTIALS`; remove `credentials.yml` (and any old `kynes/clients/*` secrets and OpenBao policy rule) once you no longer need to roll back. Request a token from a configured workspace and check that the request shows its expected client name. An in-progress request submitted before the upgrade can still be collected with its original pickup secret once the workspace has a trusted SSH identity.

### Roll back the service

Before you stop the upgraded service, [pause issuance and collect each operator's rollback record](#decide-when-to-roll-back).

Choose a maintenance window when agents can wait. While the service is stopped, online `kynes verify` exits `3` and tools that require token verification stop. Use the same variables and installation options as above. The `0.2.0` image needs both the backed-up `server.yml` (including its `clients` block) and the backed-up `kynes.db` (schema version 4). Trusted CAs and individual keys added in **Clients** during the trial disappear with the restored database. Stop the upgraded service before restoring either file. Continue to the last command only when both restores succeed:

```sh
test -s "$backup_dir/server.yml" &&
test -s "$backup_dir/kynes.db" &&
docker stop "$container" &&
cp -p "$backup_dir/server.yml" server.yml &&
docker run --rm -v "$state_mount:/data" -v "$backup_dir:/backup:ro" busybox sh -ec '
  cp /backup/kynes.db /data/kynes.db.restore
  chown 65532:65532 /data/kynes.db.restore
  chmod 0600 /data/kynes.db.restore
  mv /data/kynes.db.restore /data/kynes.db
' &&
docker rm "$container" &&
docker run -d --name "$container" \
  -p 8080:8080 \
  -v "$PWD/server.yml:/etc/kynes/server.yml:ro" \
  -v "$PWD/secrets:/run/secrets:ro" \
  -v "$state_mount:/data" \
  "$old_image"
```

Check [that it runs](#check-that-it-runs) and reload open Kynes tabs. Before returning the service to use, have every operator sign in and reapply their recorded revocations for tokens present in their restored **Tokens** list. Each operator can revoke only their own tokens. Consult the decision records before acting on restored pending requests. Agents must submit requests that disappeared again if they still need a token. On workspaces that already upgraded, remove `ssh-identity` from `client.yml`, ensure `credentials.yml` is still in place, and [restore the 0.2.0 CLI and bundled skill](install.md#restore-the-020-cli-and-skill).
