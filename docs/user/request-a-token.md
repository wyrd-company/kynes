---
title: Request a token
product: kynes
order: 6
---

Propose a token from the command line, have an operator review and sign it in the Kynes web interface, and collect it. Nobody copies or pastes the token. You need `kynes` installed and pointed at your service, with a client's credentials, as [Install Kynes](install.md#let-its-agents-submit-requests) describes.

A submitted request carries no authority of its own.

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

When the service has stored the request, `kynes request` exits `0` and prints its id and the review URL:

```text
Token request submitted.
Id:         0123456789abcdef0123456789abcdef
Status:     pending
Review URL: https://kynes.example.com/requests/0123456789abcdef0123456789abcdef
```

![Terminal recording showing kynes request submitting a token proposal and printing its id, pending status and review URL, and kynes collect waiting for the decision and printing the path of the token file, which kynes verify then checks.](assets/request-demo.gif)

In the recording, a T3 Code thread submits a request with `kynes request` and receives its id and review URL. `kynes collect` waits until the operator has approved it and prints the path of the token file, and `kynes verify` checks the token. Send the review URL to the operator.

- Use `--grant <name>=<value>` for a grant that counts only for the subject, and `--delegable-grant <name>=<value>` for one the holder may pass on.
- Use `--operator-choice` or `--operator-choice-delegable` to ask for the `operator=<handle>` grant; `--grant operator=...` is refused.
- Use `--ttl <duration>` (such as `90m`, `2h` or `1d`) to propose how long the token lasts, counted from when the operator signs it, so the time they take to review it does not shorten it. Use `--expires-at <RFC 3339 timestamp>` to propose a fixed end, or omit both to propose no expiry.
- The [command-line reference](command-line.md) lists every flag.

## Start from a template

Run `kynes templates` to list the team's templates and their current revisions, or give a name to show one. A template gives you terms to propose for review. It carries no authority by itself.

```sh
kynes templates release
kynes request --template release --grant merge=wyrd-company/kynes --wait
```

You can leave out `--label`. A grant matches a filled template grant first, then fills the first blank of its name, otherwise it adds a new grant. A filled blank keeps the template's delegability setting. The service uses the revision current at submission.

To request a personal template by name, use `--template operator/name`. Only the owner can review the request. A submission tells you whether that name exists. You learn the terms of the token when the owner approves and you collect it.

To ask an operator to save a new template or a revision, use [a template proposal](use-templates.md#propose-a-template-or-revision).

## Collect the token

Run `kynes collect` with the request's id. With `--wait` it ends once an operator has decided, and `--timeout` limits how long it waits:

```sh
kynes collect 0123456789abcdef0123456789abcdef --wait --timeout 10m
```

It writes the token to a file that only you can read, and prints the file's path:

```text
Token collected.
Id:         0123456789abcdef0123456789abcdef
Status:     approved
Token file: /home/agent/.local/state/kynes/requests/0123456789abcdef0123456789abcdef/token
```

Check it before you act. The operator may have changed what you asked for:

```sh
kynes verify --token-file /home/agent/.local/state/kynes/requests/0123456789abcdef0123456789abcdef/token
```

While the request is undecided, `kynes collect` also writes the review URL to standard error, so you can pass it on when `kynes request` was stopped before it printed one.

You can collect the token again until it expires or is revoked, for example after its file was deleted. Collect it on the machine that submitted the request, as the same user: the secret that collects it is kept there, beside the token, and knowing the id or the review URL is not enough.

To do both in one command, run `kynes request --wait`. It writes the review URL to standard error as soon as the request is stored, and ends with the path of the token file. `--json` prints the outcome of either command as one JSON object.

## Request a token for another thread

Name the thread with `--as` when you submit. You collect the token, and only that thread can use it:

```sh
kynes request --label 'Review the release' --as t3-thread:<thread-id> --grant merge=wyrd-company/kynes --ttl 2h
```

`<thread-id>` is the id the thread was given. Send the thread the content of the token file in a message, and have it verify the token before it acts. Its own `kynes verify` accepts the token, and yours answers `not-holder`.

## When a command ends without the token

| Exit code | What it means | What to do |
|---|---|---|
| `5` | The request is not decided yet, or `--timeout` ended the command first. | Run `kynes collect` again. |
| `1` | There is no token to collect: the service refused the request or does not hold it, an operator denied it, the service stopped while it was signing, or the token has expired or been revoked. Standard error says which. | Submit a new request if you still need the token. When the message says that the service does not hold the request, check the service first. |
| `3` | The service did not answer. `kynes request`, and `kynes collect` with `--wait`, try again for five minutes before they give up. | Run `kynes collect` later. The request is not lost, and it is never submitted twice. |
| `2` | The command line or the configuration is wrong, the request was not submitted from here, or the service refused the client's credentials. | Correct what the message names, then run `kynes collect`. |

`kynes request` prints the request's id before it sends anything. When it is stopped at any point after that, `kynes collect` with that id sends the request if it had not arrived, and goes on.

What a request needs is kept in `$XDG_STATE_HOME/kynes/requests/<id>`, or under `~/.local/state/kynes` when `XDG_STATE_HOME` is unset. The directory is removed when the request ends without a token, and when `kynes collect` finds that the token has expired or been revoked. You can delete it once you no longer need the token.

## Review, edit and sign or deny a request

1. Open the review URL from the agent, or sign in to Kynes and open **Requests**. The navigation badge shows how many requests wait for you.

![The Requests view listing a pending agent-submitted token request with its subject, the client it came from, proposed grants, directive, submission time and Review action.](assets/requests-pending.png)

2. Open a pending request to inspect its label, subject, operator choice, grants, directives and expiry. The request names the client it came from, such as a workspace. Every agent there shares that client's secret and can name any subject with `--as`, so the client's name does not show which thread sent the request. Agent-submitted text is untrusted: characters that would otherwise be invisible appear as Unicode marks. Confirm the subject and requested authority with the intended recipient over a trusted channel before signing.
3. Edit any field to narrow or adjust what you are willing to grant, then click **Preview** to review the subject, grants, directives and time to live that Kynes will write into the token. Kynes sets the `issued` timestamp when you sign, and counts a time to live given as a duration from there, so for those the preview shows an example. To keep what the request asks for, click **Save as template**: the request stays as it is.

![The Review token request view prefilled from an agent proposal, showing the client it came from, the editable fields, Deny request button, Datalog preview and Approve and sign token button.](assets/request-review.png)

4. Click **Approve and sign token** to sign with your keypair. The agent that asked collects the token by itself, so there is nothing to hand over. You need a keypair to sign; [Create and revoke a token](create-a-token.md#sign-in-and-create-your-keypair) covers creating one.

![The Token signed view saying that the agent that asked collects the token by itself, with the signed token string, Copy token button and summary of the approved authority.](assets/request-signed.png)

5. To refuse the request without signing a token, click **Deny request** and confirm. The agent learns of it when it collects.

Each pending request can be decided at most once. If another operator approves or denies a request while you have it open, Kynes rejects the second decision with a conflict notice and signs no duplicate token.

A request that started from a template shows its name and revision alongside the values supplied by the agent. Complete the required blank values, then preview. If you approve a request from your personal template, the agent can read the terms you kept from it in the signed token.

A request marked **Client not authenticated** was submitted before clients had credentials, and its agent cannot collect the token. Copy the token and give it to the agent.

### Finish an approval whose token was not stored

When Kynes signed the token but could not store it, for example because its disk is full, the request stays under **Requests** with the mark **Token not stored**. Nobody can use the token yet. Open the request and click **Store the token** once the cause is gone. This signs nothing again.

The signed token is held in memory. When Kynes restarts before it is stored, or while it is signing, the request becomes **Interrupted** and yields no token, and the agent has to submit a new one. **Show decided requests** lists it.
