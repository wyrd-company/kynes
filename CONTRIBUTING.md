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

`task test:openbao` runs the key custody test, and the test of agents that sign with certificates from OpenBao's SSH CA, against an OpenBao development server that it starts in Docker and removes afterwards. CI runs it as a job of its own.

`task test:browser` runs the browser test of the web interface, in `ui/e2e/`, with Playwright and one worker. It starts the development service described below, so it needs neither OpenBao nor a sign-in provider. Install its browser with `pnpm exec playwright install chromium-headless-shell` in `ui/`, and rerun that command after a Playwright update that changes the browser revision. With `KYNES_SCREENSHOTS` set to a folder, it also saves a screenshot of each view it checks, in light and dark, at a desktop and a phone width. CI runs it as a job of its own.

## Signing in without a real provider

The sign-in tests run against a stand-in OpenID Connect provider, `tests/support/oidc.rs`. It signs every sign-in in as one user, without asking anything, and checks the client secret, the redirect URI and PKCE as a strict provider does. `task stand-in:oidc` runs it as a process, with its flags after `--`, so a local `kynes serve` or a browser can sign in through it. Never expose it beyond the machine: anyone who reaches it is signed in.

```sh
task stand-in:oidc -- --operator alice                        # the claim `operator: alice` in the ID token
task stand-in:oidc -- --operator alice --claim-in userinfo    # the claim in the user-info response only
task stand-in:oidc -- --no-operator                           # no claim: Kynes refuses with missing-claim
task stand-in:oidc -- --operator 'Not A Handle'               # Kynes refuses with invalid-handle
task stand-in:oidc -- --operator alice --no-operator          # a page asks which of the two users signs in
```

Given more than one user, it shows a page with a link for each instead of signing in at once. A link carries the user's subject as `login_hint`, `stand-in-<handle>` or `stand-in-user` for the user without the claim, so a test can follow it without the page.

It listens on `127.0.0.1:9000` and publishes the issuer `http://127.0.0.1:9000` unless `--listen` or `--issuer` say otherwise, with the client id `kynes` and the secret `stand-in-secret`. `--help` lists the rest. Point Kynes at it with these settings, and register Kynes's callback with `--redirect-uri <public-url>/auth/callback` if you want the redirect URI checked:

```yaml
oidc:
  issuer-url: http://127.0.0.1:9000
  client-id: kynes
  client-secret:
    value: stand-in-secret
```

`kynes serve` also needs OpenBao. It reads `BAO_ADDR` and `VAULT_ADDR` from the environment: unset them unless they name the server you mean to use, and use a development server such as the one in `tests/openbao/compose.yml`.

## Running the image with a local stack

`task build:image` builds the container image for this machine's architecture as `kynes:dev`, or the tag in `KYNES_IMAGE`. Set `CARGO_BUILD_JOBS` to limit the build on a shared machine.

The local stack in `tests/stack/` runs that image with an OpenBao development server and the stand-in sign-in provider, and needs nothing else. It is for development and acceptance, not a deployment.

```sh
task stack:up      # builds the images, starts the stack and waits for Kynes to answer
task test:stack    # exercises sign-in, token collection, delegation and revocation against the running stack
task stack:down    # removes the containers, the network, the volumes and the state; the images stay
```

Open <http://127.0.0.1:7470> to use it. Signing in shows the stand-in provider's page, which asks whether to sign in as `boblangley`, whose `operator` claim is `boblangley`, or as a user with no claim, whom Kynes refuses. The browser must reach both Kynes and the provider, on `127.0.0.1:7470` and `127.0.0.1:7471`. Kynes shares the provider's network namespace, so it reaches the provider at the same address. The stack's OpenBao is also an SSH CA. The end-to-end test reaches it at `127.0.0.1:7472`, has it certify a new key for the principal `local-workspace`, and trusts the CA as an operator does.

`KYNES_STACK_PORT`, `KYNES_STACK_OIDC_PORT` and `KYNES_STACK_BAO_PORT` choose other ports, `KYNES_STACK_PROJECT` another Compose project name, and `KYNES_STACK_DATA` the host directory for Kynes's state, `/tmp/kynes-stack/data` by default. Set `KYNES_IMAGE` and `KYNES_STACK_OIDC_IMAGE` to use distinct image tags on a shared machine. Give the same settings to `task test:stack` and `task stack:down`.

The state directory is bind-mounted into the container, as a deployment does it, and belongs to the image's user, so `task stack:down` removes its contents from a container. OpenBao keeps the keypairs in memory, so they last until `task stack:down`; replacing the Kynes container keeps the keypairs, the tokens and the sessions. The end-to-end test replaces it part way through to show that. It can run again against the same stack. `docker image rm kynes:dev kynes-stand-in:dev` removes the images.

The SSH keys, certificates and signatures in `tests/fixtures/ssh/` were made with OpenSSH. [Their README](tests/fixtures/ssh/README.md) says how to make them again.

## Generated files and the demo

`docs/specifications/command-line.cli.json`, the reference pages in `docs/user/` (`command-line.md`, `configuration.md`, `verification-result.md` and `http-api.md`) and the copies of the definitions in `docs/user/schemas/` are generated from the command line's definitions and the specification schemas. A test fails when they differ from what would be generated. After changing a command, a flag or a schema, regenerate them and review the diff:

```sh
task docs:generate
```

The README's demo, `docs/user/assets/demo.gif`, is recorded with [VHS](https://github.com/charmbracelet/vhs) from `docs/demo/demo.tape`. The token-request terminal recording (`docs/user/assets/request-demo.gif`) and web interface screenshots (`docs/user/assets/requests-pending.png`, `docs/user/assets/request-review.png` and `docs/user/assets/request-signed.png`) are generated from synthetic data with VHS and Playwright, as are the screenshots of templates (`docs/user/assets/template-revisions.png` and `docs/user/assets/new-token-from-template.png`). Regenerate them after changing those flows:

```sh
task demo
task demo:request
task docs:capture:request
task docs:capture:templates
task docs:capture:vouchers
```

The voucher recording and detail screenshot use the local development service with synthetic data and the one-time text covered. `task docs:capture:vouchers` uses Playwright and FFmpeg to regenerate `docs/user/assets/voucher-detail.png` and `docs/user/assets/voucher-workflow.gif`.

## Working on the web interface

The interface in `ui/` is a Vite application that the binary embeds. Its look is set by [DESIGN.md](DESIGN.md), and its tokens are in `ui/src/index.css`: change both together.

To work on it with hot reload, run a development service and the Vite server side by side:

```sh
task dev:service   # http://127.0.0.1:8080
task dev           # http://127.0.0.1:5173
```

The development service, `examples/dev-service.rs`, is the real HTTP interface with keys in memory and its database in a scratch directory, both gone when it stops. It reads no configuration and no OpenBao settings. It has two routes the service does not: open <http://127.0.0.1:5173/dev/sign-in?operator=alice> to sign in as `alice`, and <http://127.0.0.1:5173/dev/storing?works=false> to make storing a token fail until you open it with `works=true`.

It trusts one client, `development`, whose private key is `examples/development-client-key`. To submit a request with it:

```sh
kynes request --service-url http://127.0.0.1:8080 --ssh-identity file:examples/development-client-key --as other:me --label demo
```

It also takes the URL of a client CA on a loopback address over `http`, which `kynes serve` never does. To try enrollment, run `kynes enroll` with another key.

`task dev` sends `/api`, `/auth`, `/dev` and `/healthz` to the service at `KYNES_URL`, `http://127.0.0.1:8080` by default. The service accepts a changing request only from its own origin, so the Vite server rewrites the browser's `Origin` header to the service's. To work against a full `kynes serve` instead, set `KYNES_URL` to its address and its `public-url` to the same. Sign-in then returns the browser to the service's own address; the session cookie is for the host, so open the Vite server on the same host name afterwards. When you run `kynes serve` by hand in a workspace that sets `BAO_ADDR` or `VAULT_ADDR`, unset both first, and give it a throwaway OpenBao.

## Recording a change for the release notes

Versions and release notes are managed with [Intentional](https://github.com/wyrd-company/intentional). A change that a user would notice carries an intent, which says how significant the change is and what to write in the changelog. Commit it with the change:

```sh
intentional add --release-unit kynes:minor --message "Say what the user can now do."
```

`kynes` is the command line, the service and the image; add `--release-unit kynes-docs:patch` as well when the change is to `docs/user/` alone. A bump says how significant the change is: `major` breaks compatibility, `minor` adds a capability and `patch` fixes a defect. Before 1.0.0, `major` gives `0.(x+1).0` and the other two give `0.x.(y+1)`. `intentional status` shows the pending intents and the versions they lead to.

## Making a release

Releases are automated by the [Intentional Release](https://intentional.foo/docs/release/) release chain rendered into `.github/workflows/` and `.github/actions/intentional-release/`.

When CI (`.github/workflows/ci.yml`) succeeds on `main` and pending intents exist under `.intentional/intents/`, `.github/workflows/version.yml` runs automatically:

1. applies the pending intents with `intentional apply`, runs `cargo update --workspace` so `Cargo.lock` matches `Cargo.toml`, and commits `chore(release): ...` directly to `main`;
2. validates the release hooks (`.github/workflows/publish-docs.yml`) and tags the version commit with `intentional tag --plan` (`X.Y.Z` for `kynes`, `kynes-docs@X.Y.Z` for `kynes-docs`), atomically pushing the commit, tags and the `intentional-release/in-flight` mark;
3. dispatches `.github/workflows/release.yml` at the tagged commit.

`.github/workflows/release.yml` carries the tagged release through build, smoke testing, publication and documentation hooks:

1. **Build and stage (`.github/workflows/build.yml`):** verifies the release record with `intentional verify`, builds native binaries on `ubuntu-24.04` (`x86_64-unknown-linux-gnu`), `ubuntu-24.04-arm` (`aarch64-unknown-linux-gnu`) and `macos-15` (`aarch64-apple-darwin`) via `.github/actions/build-release`, collects archives and writes `SHA256SUMS`, renders `Formula/kynes.rb` via `.github/actions/homebrew-formula`, builds and pushes the multi-architecture candidate container image (`linux/amd64`, `linux/arm64`) to `ghcr.io/wyrd-company/kynes:candidate-<commit>` via `.github/actions/build-image`, stages every artifact on a draft GitHub Release and attests build provenance for the staged files and candidate image digest.
2. **Smoke test (`.github/workflows/smoke.yml`):** verifies downloaded staged files against the build's SHA-256 digests, extracts and runs each target binary via `.github/actions/smoke-release`, installs and tests the staged Homebrew formula from the staged archives on Linux and macOS, and pulls and tests the candidate container image by digest via `.github/actions/smoke-image`.
3. **Publish:** publishes the draft GitHub Release (`.github/workflows/publish-github-release.yml`), promotes the verified candidate container image digest to `X.Y.Z`, `X.Y` and `latest` on GHCR (`.github/workflows/publish-ghcr.yml`), and, once the GitHub Release is live, pushes `Formula/kynes.rb` to [wyrd-company/homebrew-tools](https://github.com/wyrd-company/homebrew-tools) (`.github/workflows/publish-homebrew.yml`) and calls `.github/workflows/publish-docs.yml` with the `kynes-docs@X.Y.Z` tag to publish `docs/user/` to [wyrd.foo/docs/kynes](https://wyrd.foo/docs/kynes).
4. **End:** clears the in-flight mark and dispatches `version.yml` if new intents landed on `main` while the release was running.

To retry a failed release after a transient runner or network error, re-run the failed jobs of the `Release` workflow run: every publish step re-verifies digests and is idempotent. To abandon a broken in-flight release so a fix can land and cut the next version, run **Actions → Abandon release** (`.github/workflows/abandon.yml`) with its release tag; never move or delete a pushed tag. To publish documentation manually outside a release, run **Actions → Publish to wyrd.foo** with a tag or commit ref.

### What the release workflow needs

| What | Used by | For this repository |
|---|---|---|
| `GITHUB_TOKEN` with `contents: write`, `packages: write`, `id-token: write`, `attestations: write`, `actions: write` | `version.yml`, `release.yml`, `build.yml`, `smoke.yml`, `publish-*.yml`, `abandon.yml` | Granted by each workflow's `permissions` block. Publishes the GitHub Release, attests build provenance, pushes and promotes `ghcr.io/wyrd-company/kynes`, and advances `main` and release tags. |
| `FORMULAE_PUBLISH_KEY`, an organisation secret | `publish-homebrew.yml` | An SSH deploy key with write access to `wyrd-company/homebrew-tools`, which checks out the tap and pushes `Formula/kynes.rb`. |
| `WYRD_TOOLS_DOCS_PUBLISHER_APP_ID` and `WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY`, organisation secrets | `publish-docs.yml` (called as the `docs` hook) | The GitHub App that commits the user documentation to [wyrd-company/wyrd.foo](https://github.com/wyrd-company/wyrd.foo). |
| Runners `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15` and `ubuntu-latest` | `build.yml`, `smoke.yml`, `rehearse.yml`, `version.yml` | GitHub's hosted runners. The Linux release binaries are built on Ubuntu 24.04 and need glibc 2.39 or later; each build job's summary records the newest symbol required. |
| Pinned `wyrd-company/intentional-cli` in `.github/actions/intentional/action.yml` | `intentional-release/install` | Verified against GitHub's release attestation before running. Renovate tracks stable `0.6.x` updates via `.github/intentional/renovate.json`. |

### Rehearsing a release

`.github/workflows/rehearse.yml` runs on pull requests and `main` pushes that touch release inputs (`.intentional/**`, `Dockerfile`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `ui/package.json`, `ui/pnpm-lock.yaml`, `.github/scripts/**` or the release actions), every Monday, and on manual dispatch. It runs `.github/actions/build-release`, collects archives and `SHA256SUMS`, runs `.github/actions/smoke-release` on all three targets, renders `Formula/kynes.rb` via `.github/actions/homebrew-formula`, and installs and tests the formula with Homebrew on Linux and macOS without publishing anything. `task test:release` tests `.github/scripts/homebrew-formula.sh` (including `brew style` and `brew audit` when Homebrew is installed) and validates the release hooks locally.

## Checking dependencies for vulnerabilities

`.github/workflows/audit.yml` runs `cargo audit` and `pnpm audit` every day and when a lockfile changes. It is not part of `task check`, so a newly published advisory does not block an unrelated change. To accept an advisory that does not reach Kynes, ignore it by its id with the reason and a date to look again: in `.cargo/audit.toml` for `cargo audit`, and under `auditConfig.ignoreGhsas` in `ui/pnpm-workspace.yaml` for `pnpm audit`.
