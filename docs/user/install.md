---
title: Install Kynes
product: kynes
order: 2
install: true
---

`kynes` is one executable. The command line that verifies and delegates tokens and the service that signs them are the same binary. Install it on every machine where an agent holds a token, then point it at your Kynes service and give your agents its skill.

To run the service itself, see [Run the service](run-the-service.md).

## Install the command line

Install it with Homebrew on Linux (x86_64 or aarch64) or macOS on Apple silicon (`aarch64-apple-darwin`):

```sh
brew install wyrd-company/tools/kynes
```

The macOS Homebrew formula and release archive target Apple silicon only (no Intel macOS build). Each [GitHub release](https://github.com/wyrd-company/kynes/releases) has the binary for Linux on x86_64 and aarch64 and for macOS on aarch64, with their checksums. The Linux binaries need glibc 2.39 or later, as in Ubuntu 24.04 and Debian 13.

Check that it runs:

```sh
kynes --version
```

## Point it at your service

Use the same service address for verification, delegation and agent requests. Write its URL in `~/.config/kynes/client.yml`, the address operators open the service at, in place of `https://kynes.example.com`:

```yaml
service-url: https://kynes.example.com
```

For a single command, `--service-url <url>` or the `KYNES_SERVICE_URL` environment variable does the same. Check the configuration:

```sh
kynes config validate --mode client
```

It says the configuration is valid, with the files it read, and exits `0`; otherwise it names each problem and exits `2`. [`examples/client.yml`](examples/client.yml) is a complete example, and the [configuration reference](configuration.md) lists every setting.

## Let its agents submit requests

Submitting and collecting requests and listing team templates are signed with an SSH key or an OpenSSH user certificate. `kynes verify` and `kynes attenuate` need neither, so skip this where agents only check and pass on tokens.

> **Upgrading from 0.2.0?** Upgrade the `kynes` CLI to `0.3.0` *before* adding `ssh-identity` to `~/.config/kynes/client.yml`. A `0.2.0` CLI rejects a `client.yml` that contains `ssh-identity`, even for `kynes verify`. Kynes `0.3.0` ignores `credentials.yml` and `KYNES_CREDENTIALS` (and removes `--credentials`); once you no longer need to roll back to `0.2.0`, you can delete `credentials.yml`.

Select the one identity to sign with in `~/.config/kynes/client.yml`. This selects the user certificate with the comment `kynes-client` from the SSH agent on `SSH_AUTH_SOCK`, and is all you need when the certificate is signed by a CA that [an operator trusts](run-the-service.md#let-agents-submit-requests):

```yaml
service-url: https://kynes.example.com
ssh-identity: cert:comment:kynes-client
```

You can also select an agent identity by SHA-256 fingerprint (`fingerprint:SHA256:<digest>`), with `cert:` or `plain:` in front when the agent holds both a certificate and its plain key.

To sign directly from an unencrypted OpenSSH private key file on disk instead of an SSH agent, use `file:<path>` for a plain key or `cert-file:<path>` when its matching OpenSSH user certificate sits beside it at `<path>-cert.pub`. For a passphrase-protected key, load it into an SSH agent and use a `comment:` or `fingerprint:` selector:

```yaml
service-url: https://kynes.example.com
ssh-identity: file:~/.ssh/kynes
```

The [configuration reference](configuration.md#ssh-identity) lists every form. `kynes` signs with that identity alone, sends the signature only over verified `https` or directly to a loopback address such as `http://127.0.0.1:8080`, never follows redirects, and never sends or prints the private key. Every agent that can reach the selected key or SSH agent signs in this client's name.

When no operator trusts a CA for this machine, configure `ssh-identity` to select a **plain** SSH key (not a certificate) and enroll it:

```sh
kynes enroll --label build-server --wait
```

`--label` proposes a client name (1 to 63 lower-case letters, digits, underscores and hyphens); the operator confirms or replaces it when approving in **Clients**. Compare the SHA-256 fingerprint that `kynes enroll` prints with the operator over a channel they trust. The command exits `0` when the key is approved, `1` if it is rejected or revoked, and `5` if `--timeout` elapses while pending (run `kynes enroll` again to continue waiting). A rejected key can enroll again; a revoked key can never be approved again.

## Give your agents the skill

`kynes skill` prints the agent skill that ships with this version: how to verify and delegate tokens, request and collect approvals, and use vouchers. Save it where your agents' harness reads skills, in a folder named `kynes`. For Claude Code:

```sh
mkdir -p ~/.claude/skills/kynes &&
kynes skill > ~/.claude/skills/kynes/SKILL.md
```

The skill is compiled into the binary, so print it again after you upgrade `kynes`.

## Restore the 0.2.0 CLI and skill

On workspaces returning to a 0.2.0 service, use the archive from the [0.2.0 GitHub release](https://github.com/wyrd-company/kynes/releases/tag/0.2.0). Run the following in Bash. It selects the archive for this machine, verifies it against the published checksum, and installs the binary in a directory for this version. It needs `curl`, `tar`, and either `sha256sum` or `shasum`.

```bash
(
  set -euo pipefail
  case "$(uname -s):$(uname -m)" in
    Linux:x86_64) platform=x86_64-unknown-linux-gnu ;;
    Linux:aarch64|Linux:arm64) platform=aarch64-unknown-linux-gnu ;;
    Darwin:arm64) platform=aarch64-apple-darwin ;;
    *) echo 'No Kynes 0.2.0 archive for this platform.' >&2; exit 1 ;;
  esac
  package="kynes-0.2.0-$platform"
  archive="$package.tar.gz"
  release_url=https://github.com/wyrd-company/kynes/releases/download/0.2.0
  install_dir="$HOME/.local/kynes/0.2.0/bin"
  scratch=$(mktemp -d)
  trap 'rm -rf -- "${scratch:?}"' EXIT
  cd "$scratch"
  curl -fsSLO "$release_url/$archive"
  curl -fsSLO "$release_url/SHA256SUMS"
  awk -v archive="$archive" '$2 == archive { print; found++ } END { exit found != 1 }' SHA256SUMS > archive.sha256
  if command -v sha256sum >/dev/null; then
    sha256sum -c archive.sha256
  else
    shasum -a 256 -c archive.sha256
  fi
  tar -xzf "$archive" "$package/kynes"
  mkdir -p "$install_dir"
  install -m 0755 "$package/kynes" "$install_dir/kynes"
  "$install_dir/kynes" --version
)
```

Put `$HOME/.local/kynes/0.2.0/bin` before the Homebrew bin directory in the agent runner's `PATH`. Before running `0.2.0`, remove `ssh-identity` from `~/.config/kynes/client.yml` (a `0.2.0` CLI refuses `client.yml` if `ssh-identity` is present, even for `kynes verify`) and restore `~/.config/kynes/credentials.yml` if this workspace submits requests to the restored `0.2.0` service. Check `kynes --version` and `kynes config validate --mode client` from that environment. If the runner keeps a copy of the skill, export it again to that directory. For Claude Code:

```bash
export PATH="$HOME/.local/kynes/0.2.0/bin:$PATH"
kynes --version &&
  mkdir -p ~/.claude/skills/kynes &&
  kynes skill > ~/.claude/skills/kynes/SKILL.md
```

Restart the agent runner if needed for it to pick up the path and skill.

## Check the agent's identity

A holder's identity comes from its environment: `T3CODE_THREAD_ID` in a T3 Code thread, and `DAG_NAME` with `DAG_RUN_ID` in a Dagu step. Run `kynes whoami` where your agent runs to see what Kynes detects:

```sh
kynes whoami
```

In a T3 Code thread it prints the thread's identity:

```text
t3-thread:4f1c
```

When it detects none, it says so on standard error. Pass `--as <kind>:<id>` to `kynes verify` and `kynes attenuate` to state the identity there.
