# Changelog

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
