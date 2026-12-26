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

To upgrade the service container, pull the target tag, stop the running container, and [restrict access to its state directory](#restrict-an-existing-state-directory). Then remove the stopped container and start a new one mounted to the same configuration, secrets and `/data` volume or host directory:

```sh
docker pull ghcr.io/wyrd-company/kynes:0.2.0 &&
docker stop kynes &&
docker rm kynes &&
docker run -d --name kynes \
  -p 8080:8080 \
  -v "$PWD/server.yml:/etc/kynes/server.yml:ro" \
  -v "$PWD/secrets:/run/secrets:ro" \
  -v kynes-data:/data \
  ghcr.io/wyrd-company/kynes:0.2.0
```

Replace `0.2.0` with the version you are upgrading to. Each command runs only when the one before it succeeded: when one fails, correct what its message says and go on from that command. The running container is stopped only once the new image is there. Operators' private keys live in OpenBao, and the tokens, requests and grant names live in `/data/kynes.db` (upgraded automatically on start-up), so both survive the container replacement. A token that is being signed at the moment the service stops does not: its request becomes **Interrupted**, and the agent submits a new one. An agent that waits for a decision goes on by itself when the service is back within five minutes. An earlier version does not read a database that a later one has upgraded, so keep a copy of `kynes.db`, taken while the service is stopped, if you may want to go back. Check `/healthz` or `docker inspect --format '{{.State.Health.Status}}' kynes` once it starts.

The `kynes request` command in 0.1.4 stops working with the upgraded service. [Configure each client](#let-agents-submit-requests), upgrade the command line on agent machines with Homebrew, and re-export the bundled skill if your agents keep a copy:

```sh
brew upgrade wyrd-company/tools/kynes &&
kynes skill > ~/.claude/skills/kynes/SKILL.md
```
