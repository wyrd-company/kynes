---
title: Getting started
product: kynes
order: 0
---

In this tutorial we sign a token for an agent thread, verify it as that thread, delegate part of it to a second thread, and revoke it. We play both threads from one terminal, so we can see what each agent sees. It takes about ten minutes.

Before we start, we need:

- a Kynes service we can sign in to as an operator ([Run the service](run-the-service.md) sets one up);
- `kynes` installed and pointed at that service ([Install Kynes](install.md)).

## Sign a token

First we sign the token in the web interface.

1. Open the Kynes service and sign in. If **Key** offers to create a keypair, create it now.
2. Open **New token** and fill it in:
   - **Label**: `Kynes release night`
   - **Subject**: a T3 Code thread with the id `lead`
   - **Operator choice**: ticked, with its delegable box ticked
   - A grant `merge` with the value `wyrd-company/kynes`, delegable
   - A grant `release` with the value `wyrd-company/kynes`, not delegable
   - A directive: `Do not merge until CI is green`
   - **Time to live**: 24 hours
3. Read the preview, sign, and copy the token.

Now we keep the token in a shell variable for the rest of the tutorial. Paste it in place of `<token>`:

```sh
token='<token>'
```

## Verify it as the first thread

An agent in the thread `lead` would run `kynes verify` and find its identity in its environment. We are not in that thread, so we state the identity with `--as`:

```sh
KYNES_TOKEN="$token" kynes verify --as t3-thread:lead
```

The first line says the token is valid and held by the thread, and the rest says what it grants:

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

Notice that the operator, the grants and the directive are exactly what we signed, and the times are ours. Your handle appears where this shows `boblangley`.

## Delegate the merge grant

The first thread now hands the merge to a second thread, `helper`, for two hours. It keeps `release` to itself: that grant may not be passed on.

```sh
helper_token=$(KYNES_TOKEN="$token" kynes attenuate --as t3-thread:lead --to t3-thread:helper --keep merge=wyrd-company/kynes --ttl 2h)
```

The command prints nothing else; the new token is in `helper_token`.

## Verify it as the second thread

Now we are the second thread. We ask whether we may merge and whether we may release:

```sh
KYNES_TOKEN="$helper_token" kynes verify --as t3-thread:helper --grant merge=wyrd-company/kynes --grant release=wyrd-company/kynes
```

```text
VALID: this token carries operator boblangley's authority, and you hold it as t3-thread:helper.
HELD: merge=wyrd-company/kynes
NOT HELD: release=wyrd-company/kynes
```

Further down, the delegation shows who passed it on, and the directive is still there:

```text
Delegations: in order, each passing it to the next holder:
  1. t3-thread:lead delegated to t3-thread:helper, passing on merge=wyrd-company/kynes, expiring at 2026-12-16 10:54:24 UTC.
```

The command ends with `error: not held: release=wyrd-company/kynes` and exits `4`: the token is valid, and it holds no release grant. An agent with the Kynes skill merges, once CI is green, and declines to release.

## Revoke it

Back in the web interface, open **Tokens**. Our token is in the live list. Revoke it and confirm.

Now we verify the second thread's token again:

```sh
KYNES_TOKEN="$helper_token" kynes verify --as t3-thread:helper
```

```text
INVALID (revoked): operator boblangley revoked it, or a token it was delegated from. Do not act on this token.
```

Revoking the first token also revoked the one delegated from it, and the first thread's token fails the same way.

## What we did

We signed a token for one thread, checked it with the operator's public key, passed on a narrower copy that could only merge and expired sooner, saw that the copy held no release grant, and revoked both at once.

Next:

- [How a Kynes token carries authority](overview.md) explains why it works this way.
- [Delegate a token](delegate-a-token.md) covers real T3 Code threads and Dagu workflows.
- [Install Kynes](install.md#give-your-agents-the-skill) gives your agents the skill.
