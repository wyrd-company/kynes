# Changelog

## 0.3.0

### Breaking

- **Agent requests authenticate with SSH keys or OpenSSH user certificates over HTTPS.** The `0.3.0` service removes HTTP Basic authentication on `/api/agent/*` and rejects `clients` in `server.yml` as an unknown setting. The `0.3.0` CLI removes `--credentials` and ignores `credentials.yml` and `KYNES_CREDENTIALS`. The `0.2.0` `kynes request`, `kynes request-voucher`, `kynes request-template`, `kynes collect` and `kynes templates` commands stop working against the `0.3.0` service, and the `0.3.0` commands fail against a `0.2.0` service. Installed `0.2.0` copies of `kynes verify` and `kynes attenuate` keep working against the `0.3.0` service without an SSH identity, as long as their `client.yml` does not contain `ssh-identity`.
  
  **Upgrade the `kynes` CLI to `0.3.0` before adding `ssh-identity` to `client.yml`.** A `0.2.0` CLI refuses any `client.yml` that contains `ssh-identity`, even for `kynes verify`.
  
  Direct HTTP callers of `/api/agent/*` must replace HTTP Basic authentication with an OpenSSH SSHSIG signature in `Kynes-Signature` (namespace `kynes-agent-v1`, hash `sha512`) alongside `Kynes-Timestamp` (within 60 seconds of server time) and a fresh `Kynes-Nonce` on every call, including retries and polls. Signed-in operators manage trusted SSH certificate authorities under `/api/client-cas` and individual client keys under `/api/client-keys` (with `Kynes-Operator` and same-origin JSON checks) without restarting the service, and standalone hosts enroll plain keys via `POST` and `GET /api/agent/enroll` (`kynes enroll`). Removing a CA or revoking a key stops new requests and waiting collections immediately. [HTTP reference](https://wyrd.foo/docs/kynes/http-api)
  
  **Before upgrading, decide when to roll back.** Restoring the pre-upgrade backup restores the `0.2.0` database (schema version 4) and `server.yml`: tokens signed before the backup and revoked afterwards become valid again until revoked anew, tokens signed after the backup remain valid until expiry (or indefinitely with no expiry) with no entry to revoke on the restored service, and requests, templates, vouchers and trusted SSH CAs or client keys added after the backup disappear. Keep signing paused or short-lived while rollback is an option, and have every operator record their decisions and revocations before rolling back. [Rollback guide](https://wyrd.foo/docs/kynes/run-the-service#decide-when-to-roll-back)
  
  1. Prepare an SSH identity for each requesting workspace: either short-lived OpenSSH user certificates from an SSH CA (such as [OpenBao's SSH secrets engine](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#set-up-an-ssh-certificate-authority), serving its public key at `/v1/<ssh-mount>/public_key` with single-principal user certificates and no critical options) or an individual plain SSH key to enroll with `kynes enroll`. Keep existing `server.yml`, `credentials.yml` and OpenBao `secret/data/kynes/clients/*` secrets intact until you decide not to roll back.
  2. Stop the `0.2.0` service and privately back up `server.yml` and `/data/kynes.db`, keeping the `0.2.0` image available for rollback. During either an upgrade or a rollback, online `kynes verify` exits `3` while the service is stopped.
  3. Remove `clients` from `server.yml` (keep the existing cookie key, OIDC client secret and OpenBao key-custody configuration). Confirm any reverse proxy keeps a request timeout of at least 40 seconds and passes the signed path (apart from any stripped `public-url` path prefix), query string and raw body unchanged, and that host clocks agree within 60 seconds. Start `0.3.0`, which upgrades SQLite in place from schema version 4 to version 5 (adding empty client-trust tables while preserving operators, tokens, requests and their recorded client names, grant names, templates, revisions and vouchers; `0.2.0` shared client secrets are not converted). Check `/healthz` and reload open Kynes tabs after saving any drafts.
  4. Sign in to the web interface, open **Clients**, and register trusted SSH CA(s) (by pasted public key or HTTPS URL verified against the service host's system trust roots; `vault.ca-file` does not apply). On each requesting workspace, upgrade the `kynes` CLI to `0.3.0` and refresh installed copies of `kynes skill` first, then [set `ssh-identity` in `client.yml` and enroll any individual keys](https://wyrd.foo/docs/kynes/install#let-its-agents-submit-requests), approving them in **Clients** after comparing their SHA-256 fingerprints over a trusted channel. Confirm a new request shows its client name. Once rollback is no longer needed, delete obsolete workspace `credentials.yml` files and, if desired, remove `secret/data/kynes/clients/*` secrets and the `kynes/clients/*` OpenBao policy rule (after [checking any existing AppRole secret ID](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#check-an-existing-secret-id-first) before editing the policy).
  5. To roll back to `0.2.0`, pause issuance and collect each operator's rollback record, stop `0.3.0`, restore both the backed-up `server.yml` (with `clients`) and `kynes.db` (schema version 4), start `0.2.0`, reapply recorded revocations, remove `ssh-identity` from `client.yml` on upgraded workspaces, ensure `credentials.yml` is present, and [restore the 0.2.0 CLI and skill](https://wyrd.foo/docs/kynes/install#restore-the-020-cli-and-skill).

## 0.2.0

### Breaking

- **Agent requests require a client name and secret.** The `kynes request` command from 0.1.4 and earlier stops working against the upgraded service. Installed copies of `kynes verify` and `kynes attenuate` still work without client credentials when they can reach the service.
  
  Direct HTTP callers now submit token requests to `POST /api/agent/requests` in place of `POST /api/public/token-requests`. Use HTTP Basic with the configured client name and secret, and add `"kind": "token"` and `pickup-hash` to the existing JSON body. The `pickup-hash` is the lowercase hexadecimal SHA-256 digest of the request's pickup secret. The session list, detail, approve and deny paths move from `/api/token-requests` and its subpaths to `/api/requests` and the corresponding subpaths. On every session `POST`, `PUT` and `DELETE` under `/api/`, including previews, send one `Kynes-Operator` header matching the signed-in operator. [HTTP reference](https://wyrd.foo/docs/kynes/http-api)
  
  **Before upgrading, decide when to roll back.** After rollback, a token signed after the backup works if it has not expired, even if you revoked it before the restore. Nobody can revoke it on the restored service, so it stays valid until it expires, or indefinitely if it has no expiry. While rollback is an option, sign only short-lived tokens and give every token an expiry. Requests, templates and vouchers made since the backup are lost. Have every operator keep their own decision and revocation record. [Rollback guide](https://wyrd.foo/docs/kynes/run-the-service#decide-when-to-roll-back)
  
  1. Prepare a secret for each requesting workspace. [Check any existing OpenBao AppRole secret ID](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#check-an-existing-secret-id-first), [extend the policy](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#write-a-policy-for-the-service) and [create the client secrets](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#store-the-secret-of-each-client).
  2. Stop the old service and back up `server.yml` and `kynes.db`. During either an upgrade or a rollback, online `kynes verify` exits `3` while the service is stopped. Keep the 0.1.4 image and [restrict access to the state directory](https://wyrd.foo/docs/kynes/run-the-service#restrict-an-existing-state-directory).
  3. [Add the clients](https://wyrd.foo/docs/kynes/run-the-service#let-agents-submit-requests) and start the new service. It upgrades SQLite in place. Give any reverse proxy a timeout of at least 40 seconds for agents that wait. Save any text you need from unsaved drafts, then reload all open Kynes tabs before using them.
  4. Once the service is healthy, upgrade requesting workspaces, [configure their credentials](https://wyrd.foo/docs/kynes/install#let-its-agents-submit-requests), and refresh installed copies of `kynes skill`. Confirm a new request shows its client name. Pending requests from 0.1.4 can still be approved, with the token handed to the agent manually.

### Features

- Agents and operators can use the same approval flow for tokens, vouchers and templates.
  
  - **Collect approvals from the command line.** An agent sends the operator a review link, waits for a decision with `--wait`, and collects the result itself. `kynes collect` resumes after a stopped command or service restart, and can restore a lost token while it is live. A request can name another thread as the token's holder. A duration supplied with `kynes request --ttl` now counts from signing. In 0.1.4 it counted from submission. A token that was signed but could not be stored can be stored without signing again. Signing interrupted by a service stop is shown as interrupted and needs a new request.
  - **Reuse terms with templates.** Operators keep personal and team templates with revisions they can compare and restore. Templates can leave a value blank and include voucher limits. Agents can list team templates, request a token or voucher from one, and propose a template or a team revision for operator approval.
  - **Approve several tokens with a voucher.** Operators can create a voucher or edit and approve one an agent proposes. A voucher fixes the terms for tokens and limits how many it can produce, when it can be used, or both. The holder can get a token for itself or another thread, and can ask for fewer grants or a shorter token lifetime. Operators can see each use, stop issuance and revoke the issued tokens together. An interrupted signing can spend a use without yielding a token.

### Fixes

- The operator interface keeps decisions tied to the signed-in operator.
  
  - Refuse changes and previews from a page for a different signed-in operator and load the current session.
  - Mark hidden characters and spaces in terms and previews. Use the copy button when the exact text matters. Keep destructive actions apart, move focus to the preview, and keep the Requests count clear of the active underline.
  - Show the result of voucher cancellation and help operators find a voucher when creation's answer is lost.
  - Keep new container state directories private and stop the service cleanly as soon as it reports that it is listening.

## 0.1.4

### Fixes

- A configuration error no longer repeats what a file holds: it quotes no value, apart from a valid OpenBao address, and no name that is not a setting, and reports YAML that does not parse by line and column only. Configuration errors and `config show` no longer print the user name or password of a URL setting.
- `BAO_TOKEN` and `VAULT_TOKEN` are now used only with the server that their own `BAO_ADDR` or `VAULT_ADDR` names: when that variable is set and another server is in effect, the service refuses to start instead of sending the token there.

## 0.1.3

### Features

- Add kynes health probe command, container HEALTHCHECK, and storage/OpenBao checks in /healthz.
- Allow agents to submit token requests via kynes request and operators to review, edit, approve and sign, or deny them in the web interface.

### Fixes

- Redact internal database paths and OpenBao addresses from 5xx API responses.
- Update the bundled kynes skill for tool-checked tokens, safe Dagu token handoff, bounded unattended exit-3 retries, and kynes request, and add missing vault-auth flag descriptions.
- Show the official Kynes mark in the web interface header and sign-in page.
- Add a Report an issue link to the web interface.

## 0.1.2

### Fixes

- The web interface shows the Kynes mark as its browser tab icon.

## 0.1.1

### Fixes

- The agent skill now says how to point kynes at the service (KYNES_SERVICE_URL, --service-url or service-url in client.yml), that a T3 Code thread is named by its full id, colons included, and that a delegated token must stay with its recipient, with the service's address, so it can verify again. The new-token form sets the subject's kind when you paste what kynes whoami prints, so the token names the right holder.

## 0.1.0

### Breaking

- First release of Kynes: signed authority that operators grant to agents, and agents verify and delegate. A token states what one agent thread or workflow may do on an operator's behalf; it proves what the operator said and enforces nothing.
  
  - **Operators sign in with OpenID Connect** and are known by the handle in their `operator` claim; a person without the claim is refused. Pocket ID is the provider in the homelab.
  - **Each operator has one signing keypair.** Its private key is kept in OpenBao and never leaves the service; anyone can fetch the public key without signing in.
  - **Operators create a token for one subject** in the web interface: a T3 Code thread, a Dagu workflow, a Dagu run or another subject, with an optional operator choice, grants and directives, a delegable mark on each grant and a time to live. They see the token's contents before signing it.
  - **Grant names come from a list the operators keep**, starting with `merge` and `release`; another name can still be typed.
  - **Operators see their live tokens and revoke them.** Revoking a token also revokes every token delegated from it.
  - **`kynes attenuate` delegates** by appending a block that names the delegating holder and the recipient and keeps a subset of the delegable grants, with an optional shorter time to live and more directives. The holder's identity comes from its T3 Code thread or Dagu step.
  - **`kynes verify` checks a token** against the issuing operator's public key, its expiry, revocation and its chain of delegations, prints who granted what to whom and every directive, and exits non-zero when the token is invalid or lacks a grant asked for.
  - **`kynes skill` prints the agent skill** that tells an agent what a valid token means, how to verify one and how to delegate.
  - **Install the command line** with `brew install wyrd-company/tools/kynes` on macOS (Apple silicon) and Linux (x86_64 and aarch64), or from the GitHub release's binaries. **Run the service** from the image `ghcr.io/wyrd-company/kynes`, for linux/amd64 and linux/arm64, with its state on a volume at `/data`.
