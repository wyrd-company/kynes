#!/bin/sh
# Makes the keys, certificates and signatures of this folder again. See README.md.
set -eu
cd "$(dirname "$0")"
umask 077
rm -f ca* ed25519* p256* p384* p521* rsa* encrypted*

ssh-keygen -q -t ed25519 -N '' -C ca -f ca
ssh-keygen -q -t ed25519 -N passphrase -C kynes-client -f encrypted
ssh-keygen -q -t ed25519 -N '' -C kynes-client -f ed25519
ssh-keygen -q -t ecdsa -b 256 -N '' -C kynes-client -f p256
ssh-keygen -q -t ecdsa -b 384 -N '' -C kynes-client -f p384
ssh-keygen -q -t ecdsa -b 521 -N '' -C kynes-client -f p521
ssh-keygen -q -t rsa -b 3072 -N '' -C kynes-client -f rsa
ssh-keygen -l -f ed25519.pub | cut -d' ' -f2 > ed25519.fingerprint

# A signature with a certificate needs an agent that holds it.
eval "$(ssh-agent -s)" > /dev/null
trap 'ssh-agent -k > /dev/null' EXIT

digest() { sha256sum | cut -d' ' -f1; }
sign() { # The name of a public key or a certificate, without `.pub`.
  {
    printf 'POST\nhttps://kynes.example.com\n/kynes/api/agent/requests?a=%%2F&a=1\n'
    printf '{"label": "x"}' | digest
    printf '1797408000\nAAECAwQFBgcICQoLDA0ODw\n'
    printf %s "$(cut -d' ' -f2 "$1.pub" | base64 -d | digest)"
  } > "$1.message"
  ssh-keygen -q -Y sign -n kynes-agent-v1 -f "$1.pub" < "$1.message" > "$1.sig"
}

for key in ed25519 p256 p384 p521 rsa; do
  ssh-keygen -q -s ca -I "$key" -n tools -V always:forever "$key.pub"
  ssh-add -q "$key"
  sign "$key"
  sign "$key-cert"
done
