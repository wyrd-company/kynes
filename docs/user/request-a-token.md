---
title: Request a token
product: kynes
order: 6
---

Propose a token from the command line so an operator can review, edit, sign or deny it in the Kynes web interface. You need `kynes` installed and pointed at your service, as [Install Kynes](install.md) describes.

A submitted request carries no authority of its own. The agent waits until an operator signs a token in the web interface and hands the signed token back.

## Submit a request from the command line

Run `kynes request` with a label describing the work, the grants and directives you need, and an optional time to live. `kynes request` detects your holder identity from the environment (`T3CODE_THREAD_ID`, or `DAG_NAME` and `DAG_RUN_ID`), or takes `--as <kind>:<id>`:

```sh
kynes request \
  --label 'Kynes release night' \
  --operator-choice-delegable \
  --delegable-grant merge=wyrd-company/kynes \
  --grant release=wyrd-company/kynes \
  --directive 'Do not merge until CI is green' \
  --ttl 24h
```

When the service accepts the proposal, `kynes request` exits `0` and prints the request id and the review URL:

```text
Token request submitted.
Id:         0123456789abcdef0123456789abcdef
Status:     pending
Review URL: https://kynes.example.com/requests/0123456789abcdef0123456789abcdef
```

Pass `--json` to print the same acknowledgement as one JSON object. Send the review URL to the operator.

- Use `--grant <name>=<value>` for a grant that counts only for the subject, and `--delegable-grant <name>=<value>` for one the holder may pass on.
- Use `--operator-choice` or `--operator-choice-delegable` to ask for the `operator=<handle>` grant; `--grant operator=...` is refused.
- Use `--ttl <duration>` (such as `90m`, `2h` or `1d`) or `--expires-at <RFC 3339 timestamp>` to propose an expiry, or omit both to propose no expiry.
- `kynes request` exits `1` when the service rejects the proposal, `2` for invalid flags, missing identity or `--offline`, and `3` when the service cannot be reached. The [command-line reference](command-line.md) lists every flag.

## Review, edit and sign or deny a request

1. Open the review URL from the agent, or sign in to Kynes and open **Requests**. The navigation badge shows how many requests are pending.
2. Open a pending request to inspect its label, subject, operator choice, grants, directives and expiry. Agent-submitted text is untrusted: characters that would otherwise be invisible appear as Unicode marks.
3. Edit any field to narrow or adjust what you are willing to grant, then click **Preview** to inspect the exact authority block Kynes will sign.
4. Click **Approve and sign token** to sign with your keypair, then copy the signed token and give it to the agent. You need a keypair to sign; [Create and revoke a token](create-a-token.md#sign-in-and-create-your-keypair) covers creating one.
5. To refuse the request without signing a token, click **Deny request** and confirm.

Each pending request can be decided at most once. If another operator approves or denies a request while you have it open, Kynes rejects the second decision with a conflict notice and signs no duplicate token.

## Check the result

Once the operator hands back the signed token, run [`kynes verify`](verify-a-token.md) before acting to see the exact grants and directives the operator signed, including any edits they made during review.
