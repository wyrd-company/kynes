<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/user/assets/logo-dark.svg">
    <img src="docs/user/assets/logo.svg" alt="" width="48" align="absmiddle">
  </picture>
  Kynes
</h1>

A delegated security system.

Kynes lets an operator who works through agents sign a token that states what one thread or workflow may do on their behalf, and lets any agent check that token and pass a narrower copy on to the agents it delegates to.

![A thread verifies its token and delegates the merge grant to a second thread, which finds it holds merge but not release.](docs/user/assets/demo.gif)

In the recording, a T3 Code thread verifies the token its operator signed, delegates the `merge` grant to a second thread for two hours, and the second thread finds that it holds `merge` and not `release`, so `kynes verify` exits `4`.

## Installation

The command line, which agents run to verify, delegate and request tokens, installs with Homebrew on Linux (x86_64 or aarch64) and macOS on Apple silicon:

```sh
brew install wyrd-company/tools/kynes
```

The macOS formula and release archive target Apple silicon (`aarch64-apple-darwin`) only.

The service, which operators sign tokens in, runs from its container image, with its state on a volume at `/data`:

```sh
docker pull ghcr.io/wyrd-company/kynes
```

The service needs an OpenBao server for operators' private keys and an OpenID Connect provider that gives each operator an `operator` claim. [Run the service](docs/user/run-the-service.md) sets it up.

## Quickstart

This is the agent's side, with a token an operator signed for your T3 Code thread or Dagu workflow. Point `kynes` at your Kynes service, replacing `https://kynes.example.com`:

```sh
mkdir -p ~/.config/kynes
echo 'service-url: https://kynes.example.com' > ~/.config/kynes/client.yml
```

Verify the token, replacing `<token>` with it, and ask whether it holds the grant your work needs:

```sh
KYNES_TOKEN='<token>' kynes verify --grant merge=wyrd-company/kynes
```

`VALID` on the first line and exit code `0` mean the operator granted it to you, unless the first line says the holder was not checked: outside a T3 Code thread or Dagu step, add `--as <kind>:<id>` with your identity. Exit `4` means the token is valid but does not hold that grant.

Pass the merge grant on to another thread for two hours, replacing `<thread-id>` with its id:

```sh
KYNES_TOKEN='<token>' kynes attenuate --to t3-thread:<thread-id> --keep merge=wyrd-company/kynes --ttl 2h
```

It prints the new token. Send it to that thread, and give your agents the skill that tells them what a token means:

```sh
mkdir -p ~/.claude/skills/kynes
kynes skill > ~/.claude/skills/kynes/SKILL.md
```

The [documentation](https://wyrd.foo/docs/kynes) covers the rest: [getting started](docs/user/getting-started.md) walks one token from the operator through two threads, and the [command-line](docs/user/command-line.md) and [configuration](docs/user/configuration.md) references list every option.

## Features

- An operator signs in, creates a keypair and signs a token for one subject, with grants, directives and an optional time to live.
- An operator keeps templates of what they grant, for themselves or for every operator, with revisions to compare and restore, and starts a token or a voucher from one.
- A voucher approves token terms and limits in advance. The operator can see each use and revoke the tokens it issued.
- An agent in a trusted workspace signs its requests over HTTPS with an SSH key or OpenSSH user certificate and proposes a token, voucher or template from the command line. Operators manage trusted SSH certificate authorities and individual key approvals in the web interface, review and decide requests, and the agent collects the result (`kynes collect`).
- Any holder delegates a token by keeping a subset of its grants, and never adds to what it received.
- Anyone verifies a token with the operator's public key alone, and reads who granted what to whom.
- An operator sees their live tokens and revokes one, together with every token delegated from it.
- One binary is both the service and the command-line tool. A skill that ships with it tells an agent what a valid token means.

Kynes itself enforces nothing—a token is evidence that agents act on and external tools may check: [How a Kynes token carries authority](docs/user/overview.md) explains the model.

## Credits

- [Eclipse Biscuit](https://www.biscuitsec.org) for the token format.
- [Xolotl](https://github.com/wyrd-company/xolotl), whose repository layout and release process Kynes follows.
