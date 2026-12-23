---
title: Delegate a token
product: kynes
order: 4
---

Pass part of a token you hold to another T3 Code thread or Dagu workflow, so it can act on the grants its work needs and no more. You must hold the token: run `kynes verify` first and check that it is valid and names you as the current holder.

## Delegate to a recipient

`kynes attenuate` appends a delegation and prints the new token alone on standard output, so you can capture it. Name the recipient with `--to <kind>:<id>` and each grant to pass on with `--keep <name>=<value>`:

```sh
new_token=$(KYNES_TOKEN='<token>' kynes attenuate --to t3-thread:<thread-id> --keep merge=wyrd-company/kynes --ttl 2h)
```

Replace `<token>` with the token you hold and `<thread-id>` with the recipient thread's id.

- `--keep` passes on one grant, and may repeat. You can pass on only a grant you hold that is marked "may be passed on". `--keep-all` passes on every such grant. With neither, the recipient gets the directives and no grant.
- `--ttl` expires the new token that long from now: a number and a unit, such as `90m`, `2h` or `1d`. It cannot be later than the token's own expiry. Without it, the new token expires when yours does.
- `--directive '<text>'` adds a rule that binds the recipient and everyone after them. It may repeat.
- `--seal` stops anyone from delegating the new token further.

The recipient keeps every directive already in the token. Your identity comes from the environment, as `kynes whoami` shows it; pass `--as <kind>:<id>` to state it.

## Delegate to a T3 Code thread

A thread has its id only once it is started, and the token must name it, so work in this order:

1. Start the thread, and tell it a token is coming before it acts on the work.
2. Delegate to the id the thread was given, exactly as given, colons included: `kynes attenuate --to t3-thread:<thread-id>`. For the id `thread:delegated-task:abc`, that is `--to t3-thread:thread:delegated-task:abc`.
3. Send the thread the new token in a message, with the work and your Kynes service's address. An agent that has the [skill](install.md#give-your-agents-the-skill) verifies it before it acts, and again before an action it cannot undo, so the thread must keep the token. If you pass it in a file, the file is the thread's to keep: do not delete it.

## Delegate to a Dagu workflow

Name the workflow by its DAG name to let every run of it hold the token, or name one run:

```sh
new_token=$(KYNES_TOKEN='<token>' kynes attenuate --to dagu-workflow:<dag-name> --keep merge=wyrd-company/kynes)
```

A step identifies itself as `dagu-run:<dag-name>/<run-id>` from the `DAG_NAME` and `DAG_RUN_ID` variables Dagu sets, and that identity holds a token delegated to its workflow. Never commit a token in a DAG definition or pass it as a command-line argument: inject it into each step's `KYNES_TOKEN` environment variable from a secret store (such as OpenBao via `envconsul`), or store it in a mode-`0600` file owned by the step's user and pass `--token-file <path>`.

In an unattended Dagu step, exit `3` means the check could not be made (either the service did not answer, or `--offline` was used without a pinned key for the operator). For service failures, bound retries to at most three attempts total with short backoff; for a missing pinned key in offline mode, report the failure immediately without retrying. If the check still fails, stop the step, report that verification failed, and perform no authorized action.

## Check the new token

Verify it as the recipient will, stating its identity with `--as`:

```sh
KYNES_TOKEN="$new_token" kynes verify --as t3-thread:<thread-id>
```

The **Delegations** section shows your delegation:

```text
Delegations: in order, each passing it to the next holder:
  1. t3-thread:lead delegated to t3-thread:helper, passing on merge=wyrd-company/kynes, expiring at 2026-12-16 10:54:24 UTC.
Held by:     t3-thread:helper (the current holder). That is you.
```

## When the delegation is refused

`kynes attenuate` exits `1` and names the reason on standard error:

| Reason | Cause |
|---|---|
| `grant-not-delegable` | A `--keep` names a grant you do not hold, or one you may not pass on. |
| `expiry-too-late` | `--ttl` ends after the token's own expiry. |
| `sealed` | The token is sealed, so no one can delegate it. |
| `not-holder` | None of your identities is the token's current holder. |

It also exits `1` for a token that is invalid, with the reason `kynes verify` gives, `2` when it cannot tell who you are, and `3` when the check could not be made, as `kynes verify` does.
