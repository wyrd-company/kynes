#!/bin/sh
# Sets up the stack's OpenBao development server as docs/user/keep-keys-in-openbao.md tells an administrator to, writes the AppRole secret id where Kynes reads it, and gives the state directory to Kynes's user. It runs on every `task stack:up`, so each step can run again.
set -eu

# The development server already has a KV version 2 store at secret/.
bao policy write kynes - <<'EOF'
path "secret/data/kynes/operators/*" {
  capabilities = ["create", "read"]
}

path "secret/data/kynes/service" {
  capabilities = ["read"]
}
EOF

if ! bao auth list -format=json | grep -q '"approle/"'; then
  bao auth enable approle
fi
# The service signs in again for each signature and each request with a session, so its tokens are short-lived.
bao write auth/approle/role/kynes token_policies=kynes token_ttl=1m token_max_ttl=5m
# A fixed role id, so server.yml can name it.
bao write auth/approle/role/kynes/role-id role_id=kynes-stack
umask 077
bao write -f -field=secret_id auth/approle/role/kynes/secret-id > /secrets/openbao-secret-id
chown 65532:65532 /secrets/openbao-secret-id
chmod 0600 /secrets/openbao-secret-id

# Keep the cookie key when it is there, so sessions survive `task stack:up` again.
if ! bao kv get -mount=secret -field=cookie-key kynes/service > /dev/null 2>&1; then
  bao kv put -mount=secret kynes/service cookie-key="$(head -c 48 /dev/urandom | base64 | tr -d '\n')"
fi

# An SSH CA for the machines that agents run on. It keeps its key when the stack is started again.
if ! bao secrets list -format=json | grep -q '"ssh/"'; then
  bao secrets enable ssh
  bao write ssh/config/ca generate_signing_key=true
fi
# A certificate from this role names the client `local-workspace` and nobody else.
bao write ssh/roles/kynes-client key_type=ca allow_user_certificates=true allowed_users=local-workspace default_user=local-workspace ttl=15m max_ttl=1h

# The local client may have its key certified, and nothing else.
bao policy write kynes-stack-client - <<'EOF'
path "ssh/sign/kynes-client" {
  capabilities = ["update"]
}
EOF
bao write auth/approle/role/kynes-stack-client token_policies=kynes-stack-client token_ttl=1m token_max_ttl=5m
bao write auth/approle/role/kynes-stack-client/role-id role_id=kynes-stack-client
bao write -f -field=secret_id auth/approle/role/kynes-stack-client/secret-id > /secrets/client-secret-id

# The image's user, nonroot.
chown 65532:65532 /data
chmod 0700 /data
echo "OpenBao is set up for Kynes."
