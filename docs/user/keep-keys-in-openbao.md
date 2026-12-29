---
title: Keep operators' keys in OpenBao
product: kynes
order: 11
---

Give the Kynes service a place in OpenBao to keep operators' private keys, and credentials that reach only that place. The service writes a private key once, when an operator creates their keypair, and reads it back for each signature. A private key never appears in a response, a log line or the service's database.

These steps use the `bao` command line, signed in as an administrator of your OpenBao server.

## Enable a KV version 2 store

The service keeps each key at `<mount>/<path-prefix>/operators/<handle>`, which is `secret/kynes/operators/<handle>` by default. When your server has no KV version 2 store at `secret`, enable one:

```sh
bao secrets enable -path=secret kv-v2
```

To use another mount or prefix, set `key-custody.mount` and `key-custody.path-prefix` in the service's configuration.

## Check an existing secret id first

Skip this step for a new service, and for one that does not sign in to OpenBao with an AppRole.

The policy in the next step lets whoever holds the service's AppRole secret id read operators' private keys. So before you write it, check who can read the file that holds the secret id. The commands here use `secrets/kynes-openbao-secret-id`; use the path of yours.

```sh
ls -l secrets/kynes-openbao-secret-id*
```

- When it lists `kynes-openbao-secret-id.old`, an earlier replacement stopped before the old secret id was revoked: go on with step 2.
- A line that starts with `-rw-------` or `-r--------` means its owner alone can read the file. When that is so, and always was, go on to the policy.
- When the line holds another `r`, as `-rw-r--r--` does, or when others could read the file at any time before, replace the secret id with the steps below.

Each block below prints a last line that says what it did. Go on only when you see that line. Without it, a command failed and the ones after it did not run: correct what its message says, and run the same block again. Do not write the policy before the last step is done.

1. Keep the old secret id, so that you can revoke it later:

   ```sh
   sudo ln secrets/kynes-openbao-secret-id secrets/kynes-openbao-secret-id.old &&
   echo 'Kept the old secret id.'
   ```

   When it says that the file exists already, the old one is kept from an earlier run: go on with step 2.

2. Create a new one in a file that only the user the container runs as can read, and put it in place:

   ```sh
   (umask 077 && rm -f secrets/kynes-openbao-secret-id.new && bao write -f -field=secret_id auth/approle/role/kynes/secret-id > secrets/kynes-openbao-secret-id.new) &&
   sudo chown 65532:65532 secrets/kynes-openbao-secret-id.new &&
   sudo mv secrets/kynes-openbao-secret-id.new secrets/kynes-openbao-secret-id &&
   echo 'The new secret id is in place.'
   ```

   The service reads the file each time it signs in to OpenBao, so it uses the new one at once. When the container mounts the file itself and not its folder, create the container again.

3. Check that the service signs in to OpenBao. It does when this answers `{"status":"ok"}`:

   ```sh
   curl -fsS https://kynes.example.com/healthz
   ```

   When it does not, `sudo ln -f secrets/kynes-openbao-secret-id.old secrets/kynes-openbao-secret-id` puts the old one back while you find out why. Then go on from step 2.

4. Revoke the old one, and only then delete its file:

   ```sh
   (
     old_id=$(sudo cat secrets/kynes-openbao-secret-id.old) &&
     accessor=$(printf '%s' "$old_id" | tr -d '[:space:]' |
       bao write -field=secret_id_accessor auth/approle/role/kynes/secret-id/lookup secret_id=-) &&
     case "$accessor" in
       'Success! Data written to: auth/approle/role/kynes/secret-id/lookup')
         printf '%s\n' "$accessor" >&2
         exit 1 ;;
       '')
         echo 'OpenBao returned an empty accessor.' >&2
         exit 1 ;;
     esac &&
     printf '%s' "$accessor" |
       bao write auth/approle/role/kynes/secret-id-accessor/destroy secret_id_accessor=-
   ) &&
   sudo rm secrets/kynes-openbao-secret-id.old &&
   echo 'The old secret id is revoked.'
   ```

   `Success! Data written to: auth/approle/role/kynes/secret-id/lookup` is OpenBao's answer when the role has no such secret id, for example when an earlier run revoked it and could not delete the file. When you see that exact answer, delete the file with `sudo rm secrets/kynes-openbao-secret-id.old`. If OpenBao reports an error or an empty accessor, keep the file, fix the lookup, and retry.

   Then run the check of step 3 again. If the service no longer signs in, it was still using the old one: create the container again.

5. Wait five minutes before you write the policy, or as long as the role's `token_max_ttl` if you set another. A token that the old secret id got before you revoked it can last that long, and it gains the new policy at once.

## Write a policy for the service

**When the service already signs in to OpenBao with an AppRole, do not write this policy yet.** First follow [Check an existing secret id first](#check-an-existing-secret-id-first) to its end, and stop there if a step of it fails: with this policy, whoever holds the secret id reads operators' private keys.

The service creates and reads keys under its prefix and reads its own secrets. For an upgrade from 0.2.0, read your policy with `bao policy read kynes` and keep the rules below at the mount and prefix you use. Kynes 0.3.0 no longer reads `secret/data/kynes/clients/*`, so once you no longer need to roll back to 0.2.0 you can remove that rule and those secrets. `bao policy write` replaces the whole named policy. For a new service, save this example as `kynes.hcl`:

```hcl
path "secret/data/kynes/operators/*" {
  capabilities = ["create", "read"]
}

path "secret/data/kynes/service" {
  capabilities = ["read"]
}
```

```sh
bao policy write kynes kynes.hcl
```

The second path is for the secrets the service reads from OpenBao, such as the cookie key below. Leave it out when they come from files.

## Store the service's own secrets

Skip this step when the service has a cookie key. Keep the cookie key in OpenBao at the path the policy names. The cookie key is random text of at least 32 bytes. This passes it to `bao` on standard input and creates the path only if it has never been written. If the path already exists, keep its values. To add a missing field to an existing path, use `bao kv patch` for that field. A plain `bao kv put` replaces every field at the path.

```sh
(value=$(openssl rand -base64 48) && printf %s "$value" | bao kv put -mount=secret -cas=0 kynes/service cookie-key=-)
```

The configuration then names it by path and key:

```yaml
cookie-key:
  vault:
    path: kynes/service
    key: cookie-key
```

## Let the service sign in to OpenBao

Choose how the service authenticates, and write it under `vault.auth` in its configuration. Every secret read from OpenBao uses the same server and authentication unless it names its own.

**AppRole**, for a service that runs on its own:

The service signs in to OpenBao again for each signature, and for each request with a session when the cookie key is kept in OpenBao, so give its tokens a short lifetime: each sign-in creates a token that OpenBao keeps until it expires.

Enable the AppRole method, unless your server has it at `approle/` already:

```sh
bao auth enable approle
```

For a new service role, run this block to create it and print its role ID. For an existing role, keep its settings and run only the second command to read its role ID.

```sh
bao write auth/approle/role/kynes token_policies=kynes token_ttl=1m token_max_ttl=5m &&
bao read -field=role_id auth/approle/role/kynes/role-id
```

Create its secret id, in a file that only the user the container runs as, 65532, can read. Whoever reads that file can read every secret the policy allows:

```sh
if [ -e secrets/kynes-openbao-secret-id ]; then
  echo 'There is a secret id already, and nothing was changed.'
else
  mkdir -p secrets &&
  (umask 077 && rm -f secrets/kynes-openbao-secret-id.new && bao write -f -field=secret_id auth/approle/role/kynes/secret-id > secrets/kynes-openbao-secret-id.new) &&
  sudo chown 65532:65532 secrets/kynes-openbao-secret-id.new &&
  sudo mv secrets/kynes-openbao-secret-id.new secrets/kynes-openbao-secret-id &&
  echo 'The secret id is in secrets/kynes-openbao-secret-id.'
fi
```

When there is one already, [check it](#check-an-existing-secret-id-first) instead. When neither line is printed, a command failed and the ones after it did not run: correct what its message says, and run the block again.

```yaml
vault:
  address: https://openbao.example.com:8200
  auth:
    mode: approle
    role-id: <role-id>
    secret-id:
      file: /run/secrets/kynes-openbao-secret-id
```

Replace `<role-id>` with the role id printed above, and mount the `secrets` folder into the container at `/run/secrets`, as [Run the service](run-the-service.md#start-the-service) does.

**An OpenBao agent socket**, when an agent beside the service authenticates for it and adds its token to each request:

```yaml
vault:
  address: unix:///run/openbao/agent.sock
  auth:
    mode: none
```

**A token**, read from a file or a command:

```yaml
vault:
  address: https://openbao.example.com:8200
  auth:
    mode: token
    token:
      file: /run/secrets/kynes-openbao-token
```

`BAO_ADDR`, then `VAULT_ADDR`, sets `vault.address`, and `BAO_TOKEN`, then `VAULT_TOKEN`, sets token authentication. Like every environment variable, they override the configuration file, so leave them out of the service's environment unless they name the server it should use: authentication set in the file stays bound to the file's address, and the service refuses to start when the address comes from elsewhere. `BAO_TOKEN` is for the server that `BAO_ADDR` names, and `VAULT_TOKEN` for the one that `VAULT_ADDR` names: when a token's own address variable is set and the server in effect is another one, for instance because `KYNES_VAULT_ADDRESS` names it, the service refuses to start. Then give the authentication for that server where its address is given: with `KYNES_VAULT_AUTH_MODE` and the settings under it, or, when `--vault-address` names the server, with `--vault-auth-mode` and the `--vault-auth-` flags under it. For a server whose certificate your system does not trust, set `vault.ca-file` to a PEM file of its certificate authorities.

## Check it

Start the service as [Run the service](run-the-service.md) describes. At start-up it opens the state directory, reads the cookie key and signs in to OpenBao, and exits with a message that says why when one of them fails. After an operator creates their keypair in the web interface, their key is in OpenBao:

```sh
bao kv metadata get -mount=secret kynes/operators/<handle>
```

Replace `<handle>` with the operator's handle.

## Set up an SSH certificate authority

To let workspaces authenticate agent requests with short-lived OpenSSH user certificates instead of enrolling individual keys, enable OpenBao's SSH secrets engine as a certificate authority. The Kynes service itself needs no OpenBao policy for this mount: it reads the CA's public key from OpenBao's unauthenticated public endpoint, or from the public key an operator pastes into **Clients**.

1. Enable the SSH secrets engine at a mount of your choice (these commands use `ssh`; replace it with your mount path if you choose another) and generate a CA signing key pair:

   ```sh
   bao secrets enable -path=ssh ssh &&
   bao write ssh/config/ca generate_signing_key=true
   ```

2. Check the unauthenticated public key endpoint (`GET /v1/<ssh-mount>/public_key`):

   ```sh
   curl -fsS https://openbao.example.com:8200/v1/ssh/public_key
   ```

   It prints a single OpenSSH public key line. In Kynes, open **Clients**, add a trusted CA, and enter either that HTTPS URL or the public key it printed. When you enter a URL, Kynes verifies its HTTPS certificate against the service host's system trust roots (`vault.ca-file` applies only to the service's own OpenBao connection), follows no redirects, and caches the key locally. Rotating the CA key in OpenBao does not immediately update Kynes: trust in the old key ends only when Kynes successfully fetches and stores the new key, triggered either by an otherwise valid certificate from an unknown signer (at most once per minute per CA) or by an operator selecting **Refresh** in **Clients**. If a fetch fails, Kynes keeps trusting the previous cached key. Select **Refresh** immediately after rotating the CA key whenever trust in the previous key must end at rotation, check that no refresh error is shown, and confirm that the CA's SHA-256 fingerprint in **Clients** matches the new key.

3. Create a signing role for client user certificates. Kynes accepts only OpenSSH user certificates (`allow_user_certificates=true`), within their validity window, with **no critical options**, and with **exactly one** principal matching `^[a-z0-9][a-z0-9_-]{0,62}$` (that principal becomes the client name shown on requests):

   ```sh
   bao write ssh/roles/kynes-client \
     key_type=ca \
     allow_user_certificates=true \
     allowed_users="workspace-a,build-box" \
     default_user="workspace-a" \
     ttl=10m
   ```

   List the allowed client names in `allowed_users` (or create one role per workspace with a single allowed principal) and keep `ttl` short so compromised certificates expire quickly. Do not set `allowed_critical_options` or `default_critical_options`: Kynes rejects any certificate carrying a critical option. Noncritical extensions are ignored.

4. Grant the workspace or provisioning system that mints client certificates (not the Kynes service) an OpenBao policy with `capabilities = ["update"]` on `ssh/sign/kynes-client`. To sign a workspace's SSH public key with a single principal and save the certificate beside the private key:

   ```sh
   bao write -field=signed_key ssh/sign/kynes-client \
     public_key="@$HOME/.ssh/kynes.pub" \
     valid_principals=workspace-a > "$HOME/.ssh/kynes-cert.pub"
   ```

   Configure `ssh-identity: cert-file:~/.ssh/kynes` in `~/.config/kynes/client.yml` to sign with that key and certificate on disk, or load the key and certificate into the workspace's SSH agent and select it with `cert:comment:<comment>` or `cert:fingerprint:SHA256:<digest>`, as [Install Kynes](install.md#let-its-agents-submit-requests) describes.
