# Contributing to Kynes

## Reporting an issue

Open an issue at [wyrd-company/kynes](https://github.com/wyrd-company/kynes/issues). Say what you did, what you expected and what happened, and include the output of `kynes --version`.

## Setting up

Open the repository in its dev container. It installs Rust, Node, [Task](https://taskfile.dev) and, with `task setup`, the other tools the checks run and the git hooks.

```sh
task setup
```

## Making a change

Branch from `main`, unless the work belongs to an epic that has its own branch. Write commits as [Conventional Commits](https://www.conventionalcommits.org), which the commit-msg hook checks. Open a pull request into the branch you started from. Its description says why the change is needed and how you checked it. A reviewer who is not the author reviews it before it merges.

## Checking a change

`task check` runs everything CI runs: formatting, lints, the tests and the build.

```sh
task check
```

Run a single Rust test with `cargo test <name>`, or the web interface's tests with `pnpm test` in `ui/`. `task test` needs neither Docker nor the network.

`task test:openbao` runs the key custody test against an OpenBao development server that it starts in Docker and removes afterwards. CI runs it as a job of its own.

`task test:browser` runs the browser test of the web interface, in `ui/e2e/`, with Playwright and one worker. It starts the development service described below, so it needs neither OpenBao nor a sign-in provider. Install its browser once with `pnpm exec playwright install chromium-headless-shell` in `ui/`. With `KYNES_SCREENSHOTS` set to a folder, it also saves a screenshot of each view it checks, in light and dark, at a desktop and a phone width. CI runs it as a job of its own.

## Signing in without a real provider

The sign-in tests run against a stand-in OpenID Connect provider, `tests/support/oidc.rs`. It signs every sign-in in as one user, without asking anything, and checks the client secret, the redirect URI and PKCE as a strict provider does. `task stand-in:oidc` runs it as a process, with its flags after `--`, so a local `kynes serve` or a browser can sign in through it. Never expose it beyond the machine: anyone who reaches it is signed in.

```sh
task stand-in:oidc -- --operator alice                        # the claim `operator: alice` in the ID token
task stand-in:oidc -- --operator alice --claim-in userinfo    # the claim in the user-info response only
task stand-in:oidc -- --no-operator                           # no claim: Kynes refuses with missing-claim
task stand-in:oidc -- --operator 'Not A Handle'               # Kynes refuses with invalid-handle
```

It listens on `127.0.0.1:9000` and publishes the issuer `http://127.0.0.1:9000` unless `--listen` or `--issuer` say otherwise, with the client id `kynes` and the secret `stand-in-secret`. `--help` lists the rest. Point Kynes at it with these settings, and register Kynes's callback with `--redirect-uri <public-url>/auth/callback` if you want the redirect URI checked:

```yaml
oidc:
  issuer-url: http://127.0.0.1:9000
  client-id: kynes
  client-secret:
    value: stand-in-secret
```

`kynes serve` also needs OpenBao. It reads `BAO_ADDR` and `VAULT_ADDR` from the environment: unset them unless they name the server you mean to use, and use a development server such as the one in `tests/openbao/compose.yml`.

## Generated files and the demo

`docs/specifications/command-line.cli.json`, the reference pages in `docs/user/` (`command-line.md`, `configuration.md` and `verification-result.md`) and the copies of the definitions in `docs/user/schemas/` are generated from the command line's definitions and the specification schemas. A test fails when they differ from what would be generated. After changing a command, a flag or a schema, regenerate them and review the diff:

```sh
task docs:generate
```

The README's demo, `docs/user/assets/demo.gif`, is recorded with [VHS](https://github.com/charmbracelet/vhs) from `docs/demo/demo.tape`. Record it again after a change to what `kynes verify` or `kynes attenuate` prints:

```sh
task demo
```

## Working on the web interface

The interface in `ui/` is a Vite application that the binary embeds. Its look is set by [DESIGN.md](DESIGN.md), and its tokens are in `ui/src/index.css`: change both together.

To work on it with hot reload, run a development service and the Vite server side by side:

```sh
task dev:service   # http://127.0.0.1:8080
task dev           # http://127.0.0.1:5173
```

The development service, `examples/dev-service.rs`, is the real HTTP interface with keys in memory and its database in a scratch directory, both gone when it stops. It reads no configuration and no OpenBao settings. It has one route the service does not: open <http://127.0.0.1:5173/dev/sign-in?operator=alice> to sign in as `alice`.

`task dev` sends `/api`, `/auth`, `/dev` and `/healthz` to the service at `KYNES_URL`, `http://127.0.0.1:8080` by default. The service accepts a changing request only from its own origin, so the Vite server rewrites the browser's `Origin` header to the service's. To work against a full `kynes serve` instead, set `KYNES_URL` to its address and its `public-url` to the same. Sign-in then returns the browser to the service's own address; the session cookie is for the host, so open the Vite server on the same host name afterwards. When you run `kynes serve` by hand in a workspace that sets `BAO_ADDR` or `VAULT_ADDR`, unset both first, and give it a throwaway OpenBao.
