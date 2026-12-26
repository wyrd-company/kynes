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

## Write a policy for the service

The service creates and reads keys under its prefix, and reads its own secrets and its clients'. Save this policy as `kynes.hcl`:

```hcl
path "secret/data/kynes/operators/*" {
  capabilities = ["create", "read"]
}

path "secret/data/kynes/service" {
  capabilities = ["read"]
}

path "secret/data/kynes/clients/*" {
  capabilities = ["read"]
}
```

```sh
bao policy write kynes kynes.hcl
```

The second path is for the secrets the service reads from OpenBao, such as the cookie key below, and the third for the secrets of the clients whose agents submit requests. Leave out each one whose secrets come from files.

## Store the service's own secrets

Keep the cookie key in OpenBao, and the OIDC client secret too if you like, at the path the policy names. The cookie key is random text of at least 32 bytes. `cookie-key=-` reads it from standard input, so it is in no program's arguments, which other users of the machine can list:

```sh
openssl rand -base64 48 | tr -d '\n' | bao kv put -mount=secret kynes/service cookie-key=-
```

The configuration then names it by path and key:

```yaml
cookie-key:
  vault:
    path: kynes/service
    key: cookie-key
```

## Store the secret of each client

A [client](run-the-service.md#let-agents-submit-requests) and the service read the same secret. Keep each client's at a path of its own, and give it on standard input as the cookie key above:

```sh
openssl rand -base64 48 | tr -d '\n' | bao kv put -mount=secret kynes/clients/my-workspace secret=-
```

The service's configuration names it for that client:

```yaml
clients:
  my-workspace:
    vault:
      path: kynes/clients/my-workspace
      key: secret
```

The client's agents read it with OpenBao credentials of their own, which need to reach that one path and no other client's:

```hcl
path "secret/data/kynes/clients/my-workspace" {
  capabilities = ["read"]
}
```

## Let the service sign in to OpenBao

Choose how the service authenticates, and write it under `vault.auth` in its configuration. Every secret read from OpenBao uses the same server and authentication unless it names its own.

**AppRole**, for a service that runs on its own:

The service signs in to OpenBao again for each signature, for each request with a session when the cookie key is kept in OpenBao, and for each request from a client whose secret is, so give its tokens a short lifetime: each sign-in creates a token that OpenBao keeps until it expires.

```sh
bao auth enable approle
bao write auth/approle/role/kynes token_policies=kynes token_ttl=1m token_max_ttl=5m
bao read -field=role_id auth/approle/role/kynes/role-id
(umask 077 && bao write -f -field=secret_id auth/approle/role/kynes/secret-id > kynes-openbao-secret-id)
sudo chown 65532:65532 kynes-openbao-secret-id
```

```yaml
vault:
  address: https://openbao.example.com:8200
  auth:
    mode: approle
    role-id: <role-id>
    secret-id:
      file: /run/secrets/kynes-openbao-secret-id
```

Replace `<role-id>` with the role id the third command printed, and mount the secret id file into the container at the path the configuration names. Whoever reads that file can read every secret the policy allows, so only the user the container runs as, 65532, can read it.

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
