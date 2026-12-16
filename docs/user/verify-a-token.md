---
title: Verify a token
product: kynes
order: 3
---

Check a token you were given, see what it lets you do, and ask whether it holds the grant your work needs. You need `kynes` installed and pointed at your service, as [Install Kynes](install.md) describes.

## Verify the token

Put the token in the `KYNES_TOKEN` environment variable and run `kynes verify`. Replace `<token>` with the whole token, which starts `kynes.`:

```sh
KYNES_TOKEN='<token>' kynes verify
```

`kynes` never takes a token as an argument, so a token never shows in the process list. To read it from a file or standard input instead, use `--token-file <path>` or `--token-stdin`.

A valid token prints `VALID` on its first line, then what it says:

```text
VALID: this token carries operator boblangley's authority, and you hold it as t3-thread:lead.

Operator:    boblangley signed this token; what it grants is boblangley's word.
Public key:  from https://kynes.example.com/api/public/operators/boblangley
Label:       "Kynes release night"
Issued to:   t3-thread:lead on 2026-12-16 08:54:19 UTC (the subject).
Delegations: none; the subject holds it.
Held by:     t3-thread:lead (the current holder). That is you.
Grants:      the current holder may act on each as the operator's word:
  - operator=boblangley (may be passed on)
  - merge=wyrd-company/kynes (may be passed on)
  - release=wyrd-company/kynes (may not be passed on)
Directives:  rules that bind every holder:
  - "Do not merge until CI is green" (from the operator, boblangley)
Expires:     2026-12-17 08:54:19 UTC (in 23h 59m).
Sealed:      no; a holder may delegate it further.
```

- **Grants** are what you may do, as the operator's word. Those marked "may be passed on" are the ones you can [delegate](delegate-a-token.md).
- **Directives** bind you and every holder after you.
- **Delegations** list each holder that passed the token on, in order.

## Ask about the grant your work needs

Name each grant with `--grant <name>=<value>`, exactly as the work needs it. A grant covers only its own name and value.

```sh
KYNES_TOKEN='<token>' kynes verify --grant merge=wyrd-company/kynes --grant release=wyrd-company/kynes
```

A line under the first says `HELD` or `NOT HELD` for each:

```text
VALID: this token carries operator boblangley's authority, and you hold it as t3-thread:helper.
HELD: merge=wyrd-company/kynes
NOT HELD: release=wyrd-company/kynes
```

When a grant you asked about is not held, `kynes verify` names it on standard error and exits `4`. The token is still valid for the grants it holds.

## Read the exit code

| Exit | Meaning |
|---|---|
| `0` | The token is valid, you hold it, and every grant you asked about is held. When no identity was detected, the first line says `Whether you hold it was not checked.`; verify again with `--as`. |
| `1` | The token is invalid. The first line gives the reason, such as `expired`, `revoked` or `not-holder`. |
| `2` | The command line or the client configuration is wrong. |
| `3` | The check could not be made: the service did not answer, or `--offline` was given and the operator's key is not pinned. |
| `4` | The token is valid, and one or more grants you asked about are not held. |

An invalid token still prints what could be read from it, under a first line that says why it is invalid:

```text
INVALID (not-holder): it is held by t3-thread:helper, and none of your identities (t3-thread:other) is that holder. Do not act on this token.
```

`not-holder` means the token was issued or delegated to another identity. Run `kynes whoami` and send its output to whoever gave you the token, so they can delegate it to you. The [command-line reference](command-line.md) lists every reason.

## Read the result in a script

`--json` prints the same result as one JSON object, and the exit code is the same:

```sh
KYNES_TOKEN='<token>' kynes verify --grant merge=wyrd-company/kynes --json
```

The [verification result reference](verification-result.md) describes every field.

## Verify without the service

When the service cannot be reached, `kynes verify` exits `3`, even when it has the operator's key, because it cannot check revocation. To verify offline, pin the operator's public key in `~/.config/kynes/client.yml` and pass `--offline`. Copy the key, in the `ed25519/<hex>` form, from the service's `/api/public/operators/<operator>`, or ask the operator for it. Under `pinned-keys`, each operator's handle names their key:

```yaml
pinned-keys:
  boblangley: ed25519/0f6c3a9d2b7e41c58a90d4f3e2b1c6a7d8e9f0a1b2c3d4e5f60718293a4b5c6d
```

```sh
KYNES_TOKEN='<token>' kynes verify --offline
```

The first line then ends with `Revocation was NOT checked.`: a token the operator has revoked reads as valid offline.
