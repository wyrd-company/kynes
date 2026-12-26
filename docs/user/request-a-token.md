---
title: Request a token
product: kynes
order: 6
---

Propose a token from the command line so an operator can review, edit, sign or deny it in the Kynes web interface. You need `kynes` installed and pointed at your service, with a client's credentials, as [Install Kynes](install.md#let-its-agents-submit-requests) describes.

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

![Terminal recording showing kynes request submitting a token proposal, printing its id, pending status and review URL, and repeating with --json.](assets/request-demo.gif)

In the recording, a T3 Code thread submits a token request with `kynes request`, receives the request id, `pending` status and review URL, and submits a second request with `--json` to print the machine-readable acknowledgement. Send the review URL to the operator.

- Use `--grant <name>=<value>` for a grant that counts only for the subject, and `--delegable-grant <name>=<value>` for one the holder may pass on.
- Use `--operator-choice` or `--operator-choice-delegable` to ask for the `operator=<handle>` grant; `--grant operator=...` is refused.
- Use `--ttl <duration>` (such as `90m`, `2h` or `1d`) or `--expires-at <RFC 3339 timestamp>` to propose an expiry, or omit both to propose no expiry.
- `kynes request` exits `1` when the service rejects the proposal, `2` for invalid flags, a missing identity, offline mode, or credentials that are missing or refused, and `3` when the service cannot be reached. The [command-line reference](command-line.md) lists every flag.

## Review, edit and sign or deny a request

1. Open the review URL from the agent, or sign in to Kynes and open **Requests**. The navigation badge shows how many requests are pending.

![The Requests view listing a pending agent-submitted token request with its subject, the client it came from, proposed grants, directive, submission time and Review action.](assets/requests-pending.png)

2. Open a pending request to inspect its label, subject, operator choice, grants, directives and expiry. The request names the client it came from, such as a workspace. Every agent there shares that client's secret and can name any subject with `--as`, so the client's name does not show which thread sent the request. Agent-submitted text is untrusted: characters that would otherwise be invisible appear as Unicode marks. Confirm the subject and requested authority with the intended recipient over a trusted channel before signing.
3. Edit any field to narrow or adjust what you are willing to grant, then click **Preview** to review the subject, grants, directives and expiry that Kynes will write into the token (Kynes sets the `issued` timestamp at the moment you sign).

![The Review token request view prefilled from an agent proposal, showing the client it came from, the editable fields, Deny request button, Datalog preview and Approve and sign token button.](assets/request-review.png)

4. Click **Approve and sign token** to sign with your keypair, then copy the signed token and give it to the agent. You need a keypair to sign; [Create and revoke a token](create-a-token.md#sign-in-and-create-your-keypair) covers creating one.

![The Token signed view displaying the signed token string, Copy token button and summary of the approved authority.](assets/request-signed.png)

5. To refuse the request without signing a token, click **Deny request** and confirm.

Each pending request can be decided at most once. If another operator approves or denies a request while you have it open, Kynes rejects the second decision with a conflict notice and signs no duplicate token.

## Check the result

Once the operator hands back the signed token, run [`kynes verify`](verify-a-token.md) before acting to see the exact grants and directives the operator signed, including any edits they made during review.
