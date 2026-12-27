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
- The URL operators will open the service at. Serve it over HTTPS, through your reverse proxy, so session cookies are marked `Secure`. Set `public-url` to exactly that URL: the service accepts authenticated requests that change state only from that origin. Let the proxy keep a request open for at least 40 seconds: an agent that waits for a decision asks Kynes to hold its request for 30. Agents' requests need no such origin; they carry [a client's credentials](#let-agents-submit-requests).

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

The service accepts requests only from the clients it is configured with. A client is a place where agents run, such as one workspace. It has a name and a secret, which its agents share, and the web interface shows the name on each request, so you see where it came from. A service with no `clients` accepts no request, and agents can still verify and delegate tokens.

1. Choose a name for the client in lower-case letters, digits and hyphens, such as `my-workspace`.
2. Create its secret, of at least 32 characters, where both the service and that client's agents can read it. The commands here never show it, so it stays out of a recorded terminal or a job's log.

   In OpenBao, follow [Store the secret of each client](keep-keys-in-openbao.md#store-the-secret-of-each-client).

   In files, write it beside the service's other secrets, readable by you alone, then to the client's machine for the user its agents run as, and then give the service's copy to the user the container runs as. Replace `agents@build-server.example.com` with that user and machine:

   ```sh
   mkdir -p secrets &&
   (umask 077 && rm -f secrets/kynes-client-build-server.new && openssl rand -base64 48 > secrets/kynes-client-build-server.new) &&
   ssh agents@build-server.example.com 'umask 077 && mkdir -p ~/.config/kynes && rm -f ~/.config/kynes/client-secret.new && cat > ~/.config/kynes/client-secret.new && mv ~/.config/kynes/client-secret.new ~/.config/kynes/client-secret' < secrets/kynes-client-build-server.new &&
   sudo chown 65532:65532 secrets/kynes-client-build-server.new &&
   sudo mv secrets/kynes-client-build-server.new secrets/kynes-client-build-server &&
   echo 'Both sides have the secret.'
   ```

   Each command runs only when the one before it succeeded. When the last line is not printed, the two sides may hold different secrets, and the service refuses the client: correct what the message says and run the block again.

3. Add the client to `server.yml`, with the source the service reads the secret from. This names one client whose secret is in OpenBao and one whose secret is in a file:

   ```yaml
   clients:
     my-workspace:
       vault:
         path: kynes/clients/my-workspace
         key: secret
     build-server:
       file: /run/secrets/kynes-client-build-server
   ```

4. Restart the service, which reads the list of clients when it starts.
5. On the client's machine, name the client and where its secret is, as [Install Kynes](install.md#let-its-agents-submit-requests) describes, and run `kynes request` there: the request appears under **Requests** with the client's name.

The service reads a client's secret for each request, so a changed secret takes effect at once, without a restart, and affects no other client. To stop a client, remove it from `clients` and restart the service.

## Upgrade

Each release publishes three image tags to GitHub Container Registry: the exact version (`ghcr.io/wyrd-company/kynes:X.Y.Z`), the minor line (`ghcr.io/wyrd-company/kynes:X.Y`), and `ghcr.io/wyrd-company/kynes:latest`. Pin to `:X.Y.Z` for controlled rollouts or `:X.Y` to follow patch releases.

### Decide when to roll back

Keep signing paused through the backup and the trial of the upgraded service. Before stopping it, ask every operator to stop signing tokens and approving token or voucher requests. The 0.1.4 service has no vouchers. On the upgraded service, each operator must cancel any voucher that can still issue tokens before the rollback record is taken. In **Vouchers**, open each live voucher, choose **Cancel voucher**, then **Cancel voucher only**. Wait for each cancellation to be confirmed. During the trial, leave voucher creation and approval paused. If the trial requires issuing tokens, give every token a short lifetime, including tokens from any voucher you deliberately test, and never select **No expiry** while rollback is an option.

Restoring the backup restores both its token list and its revocation list:

- A token signed before the backup and revoked afterwards becomes valid again if it is still within its lifetime. Its operator can revoke it again after the restore.
- A token signed after the backup keeps working until it expires, even if it was revoked before the restore. That includes tokens issued through vouchers. These tokens have no entry on the restored service, so they cannot be revoked there. A token without an expiry remains valid indefinitely.

Requests return to their state at the backup. A request pending then becomes **Pending** again if you approved or denied it afterwards. Approving it again signs a second token while the first stays valid and unlisted. Requests submitted afterwards disappear, along with templates, revisions, vouchers and their history created during the trial.

Before you stop the upgraded service, have every operator sign in with their own account, wait for any signatures in progress to finish, and make their own rollback record. In **Requests**, turn on **Show decided requests** and record the label and approval or denial of each request decided since the backup. Choose **View** on that row and record the ID from the last part of the page address. In **Tokens**, record the label, subject and expiry shown on the token's row before revoking it, including when revoking through a voucher. Turn on **Show expired and revoked tokens** to see which tokens were revoked since the backup. Each operator's lists show their own decisions and revocations. Keep the records available during the restore.

Make the decision to keep the upgrade before you resume issuing tokens. If you already issued any during the trial, keep the upgraded database and fix the service in place while any of them still has authority you may need to revoke. If any has no expiry, keep the upgraded database.

### Upgrade the service

Upgrade the service before any agent's CLI. The 0.1.4 `kynes request` command fails against the upgraded service, and the upgraded command fails against a 0.1.4 service. If a command fails during the upgrade or rollback, fix the error before continuing.

1. **Prepare client secrets.** When you use OpenBao, [check any existing AppRole secret ID](keep-keys-in-openbao.md#check-an-existing-secret-id-first), [extend the service's existing policy](keep-keys-in-openbao.md#write-a-policy-for-the-service), and [create each client's secret](keep-keys-in-openbao.md#store-the-secret-of-each-client), in that order. Prepare credentials for each requesting workspace. Keep the existing cookie key and OIDC client secret. Keep the running service's `server.yml` in place until it is stopped.
2. **Stop and back up the old service.** Choose a maintenance window when agents can wait. While the service is stopped, online `kynes verify` exits `3` and tools that require token verification stop. In the directory containing `server.yml`, set the image tags, the container name and the state mount to match your installation. For a bind mount, set `state_mount` to the absolute host directory. Choose a backup directory that does not yet exist. Keep the old image available for rollback and reuse these variables for the commands below.

   ```sh
   old_image=ghcr.io/wyrd-company/kynes:0.1.4
   new_image=ghcr.io/wyrd-company/kynes:0.2.0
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
3. **Configure and start the upgraded service.** While the old service is still stopped, add the [`clients` entries](#let-agents-submit-requests) to `server.yml`. The old service would refuse that setting on restart. If you use a reverse proxy, give it a request timeout of at least 40 seconds so agents can wait for decisions. Reuse the existing port, secrets mount, and any other Docker options for your installation:

   ```sh
   docker rm "$container" &&
   docker run -d --name "$container" \
     -p 8080:8080 \
     -v "$PWD/server.yml:/etc/kynes/server.yml:ro" \
     -v "$PWD/secrets:/run/secrets:ro" \
     -v "$state_mount:/data" \
     "$new_image"
   ```

   Check [that it runs](#check-that-it-runs). Startup upgrades the database in place. Operators' keys remain in OpenBao, and the tokens, requests and grant names remain in the database. A request being signed at shutdown becomes **Interrupted**, and the agent submits a new one. A current CLI waiting for a decision continues when the service comes back within five minutes. Save any draft text you need outside Kynes, then reload all open Kynes tabs before continuing.
4. **Upgrade and configure the requesting workspaces.** Once the upgraded service is healthy, upgrade their CLI, [configure the client's credentials](install.md#let-its-agents-submit-requests), and re-export the bundled skill if agents keep a copy. For Homebrew and Claude Code:

   ```sh
   brew upgrade wyrd-company/tools/kynes &&
   kynes skill > ~/.claude/skills/kynes/SKILL.md
   ```

   Request a token from a configured workspace and check that the request shows its client name.

### Roll back the service

Before you stop the upgraded service, [pause issuance and collect each operator's rollback record](#decide-when-to-roll-back).

Choose a maintenance window when agents can wait. While the service is stopped, online `kynes verify` exits `3` and tools that require token verification stop. Use the same variables and installation options as above. The old image needs both the old configuration and the old database. Stop the upgraded service before restoring either file. Continue to the last command only when both restores succeed:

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

Check [that it runs](#check-that-it-runs) and reload open Kynes tabs. Before returning the service to use, have every operator sign in and reapply their recorded revocations for tokens present in their restored **Tokens** list. Each operator can revoke only their own tokens. Consult the decision records before acting on restored pending requests. Agents must submit requests that disappeared again if they still need a token. [Restore the 0.1.4 CLI and bundled skill](install.md#restore-the-014-cli-and-skill) on workspaces that already upgraded.
