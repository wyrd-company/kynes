---
title: How a Kynes token carries authority
product: kynes
order: 1
---

An operator who works through agents gives them authority in prose: "you may merge this pull request". An agent that receives that sentence from another agent cannot tell whether the operator said it, so it either trusts a claim it cannot check or stops to ask. Kynes replaces the sentence with a token the operator signs, which any agent can check and pass on.

## The parts of a token

A token is issued by one **operator**, a person known by a handle such as `boblangley`, to one **subject**: a T3 Code thread, a Dagu workflow, a single Dagu run, or another identity, written `<kind>:<id>` such as `t3-thread:4f1c`. It holds:

- **Grants.** Each is a name and a value, such as `merge` for `wyrd-company/kynes`, written `merge=wyrd-company/kynes`. Kynes gives a grant no meaning of its own: its meaning is the plain sense of its words, read by the agents and tools that act on it. A grant covers exactly its name and value; a value is never a pattern.
- **The operator choice.** The grant `operator=<handle>` says the holder works for that operator: it may register that operator for its commits and pushes, and act on their behalf within the token's other grants and directives. It is not leave to make decisions for them.
- **Delegable marks.** Each grant is marked as one the holder may pass on, or one that counts only for the subject.
- **Directives.** Rules of engagement in prose, such as "Do not merge until CI is green". Every directive binds every holder of the token.
- **A time to live.** A token may expire, a set time after it is signed or at a date, and once it has, it is invalid.

A token is written `kynes.<operator>.<biscuit>` and holds no whitespace, so it survives being pasted into a prompt. The handle at the front tells a verifier whose public key to use.

## Signing, delegating and verifying

An operator creates a keypair once. The private key stays in OpenBao, and only the service uses it. The operator can sign a token directly, review and sign [an agent's request](request-a-token.md), or approve the terms of multiple tokens in advance with [a voucher](use-vouchers.md). A pending request carries no authority. To submit or collect a request, the client signs each HTTPS call with an SSH key or an OpenSSH user certificate from a certificate authority an operator trusts, and collection also requires the private pickup information from the original submission. Operators manage trusted SSH certificate authorities and individual key approvals in **Clients** without restarting the service, and revoking trust stops both new requests and waiting collections immediately.

An operator who signs similar tokens again and again saves what they grant as a [template](use-templates.md), for themselves or for the team, and starts the next token, voucher or request from it. A template carries no authority. A token or voucher keeps the terms the operator approved even when the template is edited or deleted.

A holder delegates with `kynes attenuate`. It appends a block that names the holder and the recipient and keeps a subset of the grants the holder may pass on. It may add directives and shorten the time to live. It cannot add a grant, lengthen the time to live, or remove a directive, so authority only narrows as it travels. A holder may also seal the token, after which no one can delegate it further.

Anyone verifies a token with `kynes verify`. The check needs the token and the operator's public key, which the service publishes without sign-in, and makes no call to anyone who signed or delegated it. It checks the signatures, the expiry, revocation, the chain of delegations, and that the identity running the check is the current holder. It then prints, in sentences, who granted what to whom, the grants the holder may act on, and every directive with its author.

Tokens are [Eclipse Biscuit](https://www.biscuitsec.org) tokens. Biscuit provides the signed first block, blocks any holder can append without the issuer, and verification with the public key alone.

## A token is evidence

A token records what the operator granted. Kynes itself enforces nothing: a token does not unlock or block an action on its own, though an external tool (such as a workspace's Git shim) may check a token before it acts. Everywhere else, the agents that hold a token act on it, and the [skill](install.md#give-your-agents-the-skill) that ships with `kynes` tells them how: a token that verifies is the operator's word however it reached them, a grant it does not hold is declined, and its directives bind them.

A token adds authority and removes no rule. The holder's task, its instructions and the rules of the repository it works in still apply.

## What a token does not prove

A holder states its own identity, taken from its environment: the thread id in a T3 Code thread, and the DAG name and run id in a Dagu step. Anyone with a copy of a token can append a block to it. A token therefore proves what the operator signed. It does not prove who delegated it or who presents it. Kynes is built for agents that are honest about who they are, and a token is passed only to the thread or workflow it is delegated to.

## Revocation

The operator sees their live tokens in the web interface and can revoke any of them. Revoking a token puts the identifier of its first block on the service's revoked list. Every token delegated from it carries the same first block, so they fail verification too. `kynes verify` fetches the list on every check. With `--offline` it makes no network call and the result says revocation was not checked, so a revoked token reads as valid; skipping the check is always the caller's choice.

## Where to go next

- [Getting started](getting-started.md) walks one token from the operator to two agent threads and back.
- [Verify a token](verify-a-token.md), [Delegate a token](delegate-a-token.md) and [Request a token](request-a-token.md) cover the holder's side.
- [Keep terms as templates](use-templates.md) and [Approve tokens in advance with a voucher](use-vouchers.md) cover reusable terms and advance approval.
- [Run the service](run-the-service.md) covers installation and upgrades.
