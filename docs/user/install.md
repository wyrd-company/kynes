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

`kynes verify` and `kynes attenuate` fetch operators' public keys and the revoked list from your Kynes service, and `kynes request` submits token requests to it. Write its URL in `~/.config/kynes/client.yml`, the address operators open the service at, in place of `https://kynes.example.com`:

```yaml
service-url: https://kynes.example.com
```

For a single command, `--service-url <url>` or the `KYNES_SERVICE_URL` environment variable does the same. Check the configuration:

```sh
kynes config validate --mode client
```

It says the configuration is valid, with the files it read, and exits `0`; otherwise it names each problem and exits `2`. [`examples/client.yml`](examples/client.yml) is a complete example, and the [configuration reference](configuration.md) lists every setting.

## Let its agents submit requests

`kynes request`, `kynes collect` and `kynes templates` send the name and secret of a client, the place your agents run in, such as this workspace. `kynes verify` and `kynes attenuate` need neither, so skip this where agents only check and pass on tokens.

Whoever runs the service [adds the client](run-the-service.md#let-agents-submit-requests), and tells you its name and where to read its secret. Write both in `~/.config/kynes/credentials.yml`, under the URL that `client.yml` has. This reads the secret from a file. The [same steps](run-the-service.md#let-agents-submit-requests) put it there, readable only by the user your agents run as, without showing it:

```yaml
https://kynes.example.com:
  name: my-workspace
  secret:
    file: ~/.config/kynes/client-secret
```

This reads it from OpenBao, through the socket of an agent that authenticates for this machine:

```yaml
https://kynes.example.com:
  name: my-workspace
  secret:
    vault:
      address: unix:///run/openbao/agent.sock
      path: kynes/clients/my-workspace
      key: secret
      auth:
        mode: none
```

A `command` that prints the secret works too; the [configuration reference](configuration.md#client-credentials) lists every field. `kynes config validate --mode client` checks this file with the rest, and reads no secret.

Every agent here shares the secret, and whoever reads it can submit requests in this client's name, so keep it readable only by the user your agents run as. `kynes` sends it to that one URL, over `https` or to a loopback address such as `http://127.0.0.1:8080`, and never prints it.

## Give your agents the skill

`kynes skill` prints the agent skill that ships with this version: what a valid token means, how to verify one, what to do when a grant is not held, and how to delegate. Save it where your agents' harness reads skills, in a folder named `kynes`. For Claude Code:

```sh
mkdir -p ~/.claude/skills/kynes &&
kynes skill > ~/.claude/skills/kynes/SKILL.md
```

The skill is compiled into the binary, so print it again after you upgrade `kynes`.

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
