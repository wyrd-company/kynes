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

The service creates and reads keys under its prefix, and reads its own secrets. Save this policy as `kynes.hcl`:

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

Keep the cookie key in OpenBao, and the OIDC client secret too if you like, at the path the policy names. The cookie key is random text of at least 32 bytes:

```sh
bao kv put -mount=secret kynes/service cookie-key="$(openssl rand -base64 48)"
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

```sh
bao auth enable approle
bao write auth/approle/role/kynes token_policies=kynes
bao read -field=role_id auth/approle/role/kynes/role-id
bao write -f -field=secret_id auth/approle/role/kynes/secret-id > kynes-openbao-secret-id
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

Replace `<role-id>` with the role id the third command printed, and mount the secret id file into the container at the path the configuration names.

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

`BAO_ADDR` and `BAO_TOKEN`, and `VAULT_ADDR` and `VAULT_TOKEN`, set the address and a token when the configuration does not. For a server whose certificate your system does not trust, set `vault.ca-file` to a PEM file of its certificate authorities.

## Check it

Start the service as [Run the service](run-the-service.md) describes. It checks that it can authenticate to OpenBao and the state directory at start-up, and exits with a message that says why when it cannot. After an operator creates their keypair in the web interface, their key is in OpenBao:

```sh
bao kv metadata get -mount=secret kynes/operators/<handle>
```

Replace `<handle>` with the operator's handle.
