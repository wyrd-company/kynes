# Changelog

## 0.1.5

### Features

- The Kynes guides cover [SSH client authentication and key enrollment](https://wyrd.foo/docs/kynes/install#let-its-agents-submit-requests), [managing trusted SSH CAs and individual client keys](https://wyrd.foo/docs/kynes/run-the-service#let-agents-submit-requests), [setting up an OpenBao SSH certificate authority](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#set-up-an-ssh-certificate-authority), [signing agent HTTP requests](https://wyrd.foo/docs/kynes/http-api#agent-endpoints), and [upgrading and rolling back from 0.2.0](https://wyrd.foo/docs/kynes/run-the-service#upgrade).

## 0.1.4

### Fixes

- The guides for client credentials, templates, vouchers and the upgrade from 0.1.4 reach the website. Publishing them with 0.1.3 failed.

## 0.1.3

### Features

- The Kynes guides cover [client credentials](https://wyrd.foo/docs/kynes/install#let-its-agents-submit-requests), [collecting approvals](https://wyrd.foo/docs/kynes/request-a-token), [templates](https://wyrd.foo/docs/kynes/use-templates), [vouchers](https://wyrd.foo/docs/kynes/use-vouchers), and [upgrading and rolling back from 0.1.4](https://wyrd.foo/docs/kynes/run-the-service#upgrade).

## 0.1.2

### Features

- Add the request-a-token user guide, expand service and Homebrew upgrade instructions, clarify Apple silicon macOS support and tool-checked token wording, and fill in vault-auth flag descriptions.

## 0.1.1

### Fixes

- The documentation, the README and link previews show the Kynes mark: a nested seal with a gold centre.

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
