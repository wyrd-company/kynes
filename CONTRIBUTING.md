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
task test:stack    # the end-to-end test of the issue's acceptance scenario, against the running stack
task stack:down    # removes the containers, the network, the volumes and the state; the images stay
```

Open <http://127.0.0.1:7470> to use it. Signing in shows the stand-in provider's page, which asks whether to sign in as `boblangley`, whose `operator` claim is `boblangley`, or as a user with no claim, whom Kynes refuses. The browser must reach both Kynes and the provider, on `127.0.0.1:7470` and `127.0.0.1:7471`; Kynes shares the provider's network namespace, so it reaches the provider at the same address. `KYNES_STACK_PORT` and `KYNES_STACK_OIDC_PORT` choose other ports, `KYNES_STACK_PROJECT` another Compose project name, and `KYNES_STACK_DATA` the host directory for Kynes's state, `/tmp/kynes-stack/data` by default. Give all of them again to `task test:stack` and `task stack:down`.

The state directory is bind-mounted into the container, as a deployment does it, and belongs to the image's user, so `task stack:down` removes its contents from a container. OpenBao keeps the keypairs in memory, so they last until `task stack:down`; replacing the Kynes container keeps the keypairs, the tokens and the sessions. The end-to-end test replaces it part way through to show that. It can run again against the same stack. `docker image rm kynes:dev kynes-stand-in:dev` removes the images.

## Generated files and the demo

`docs/specifications/command-line.cli.json`, the reference pages in `docs/user/` (`command-line.md`, `configuration.md` and `verification-result.md`) and the copies of the definitions in `docs/user/schemas/` are generated from the command line's definitions and the specification schemas. A test fails when they differ from what would be generated. After changing a command, a flag or a schema, regenerate them and review the diff:

```sh
task docs:generate
```

The README's demo, `docs/user/assets/demo.gif`, is recorded with [VHS](https://github.com/charmbracelet/vhs) from `docs/demo/demo.tape`. The token-request terminal recording (`docs/user/assets/request-demo.gif`) and web interface screenshots (`docs/user/assets/requests-pending.png`, `docs/user/assets/request-review.png` and `docs/user/assets/request-signed.png`) are generated from synthetic data with VHS and Playwright. Regenerate them after changing those flows:

```sh
task demo
task demo:request
task docs:capture:request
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

## Recording a change for the release notes

Versions and release notes are managed with [Intentional](https://github.com/wyrd-company/intentional). A change that a user would notice carries an intent, which says how significant the change is and what to write in the changelog. Commit it with the change:

```sh
intentional add --release-unit kynes:minor --message "Say what the user can now do."
```

`kynes` is the command line, the service and the image; add `--release-unit kynes-docs:patch` as well when the change is to `docs/user/` alone. A bump says how significant the change is: `major` breaks compatibility, `minor` adds a capability and `patch` fixes a defect. Before 1.0.0, `major` gives `0.(x+1).0` and the other two give `0.x.(y+1)`. `intentional status` shows the pending intents and the versions they lead to.

## Making a release

A release is an annotated tag `X.Y.Z`, without a `v`, that Intentional writes on the commit that applies the release. Pushing it starts `.github/workflows/release.yml`, which:

1. checks the tag: it runs `intentional check`, and `.github/scripts/release-tag.sh` refuses any tag that is not an Intentional release record of the `kynes` unit, or whose commit does not carry the version in `Cargo.toml` and `Cargo.lock` and a section for it in `CHANGELOG.md`; a baseline record releases nothing;
2. runs everything CI's check job runs;
3. builds `kynes` for Linux on x86_64 and aarch64 and for macOS on aarch64, each on a runner of its own architecture, and packs each into `kynes-X.Y.Z-<target>.tar.gz` with the README, the license and the changelog, beside its `.sha256` file;
4. creates the GitHub release with those six files, and the changelog's section as its notes;
5. builds the image for linux/amd64 and linux/arm64, each on its own architecture, and publishes `ghcr.io/wyrd-company/kynes` tagged `X.Y.Z`, `X.Y` and `latest`, then checks that all three name the same manifest with both architectures;
6. writes `Formula/kynes.rb` with `.github/scripts/homebrew-formula.sh`, installs it with Homebrew from the run's own archives on Linux and macOS and runs its test, and then, once the GitHub release exists, commits it to [wyrd-company/homebrew-tools](https://github.com/wyrd-company/homebrew-tools).

The steps, from a clean checkout of `main` with every change for the release merged and CI green on it:

1. **The first release only:** record the baseline that 0.1.0 starts from, on the current commit, where `Cargo.toml` and `docs/user/docs.yml` say `0.0.0`, and push it. The release workflow runs for `0.0.0` and stops at its first job, saying the tag is a baseline.

   ```sh
   intentional tag --baseline
   git push origin 0.0.0 kynes-docs@0.0.0
   ```

2. Check the pending intents and the versions they give, then apply them. `intentional apply` writes the version into `Cargo.toml` and `docs/user/docs.yml`, writes `CHANGELOG.md` and `docs/user/CHANGELOG.md`, and removes the intents it used. It does not write `Cargo.lock`, so update it, or every `--locked` build of the release fails.

   ```sh
   intentional status && intentional check
   intentional plan > release-plan.json
   intentional apply
   cargo update -w --offline
   task check
   ```

3. Commit the result, the plan included, and open a pull request into `main` with only that commit. It changes release inputs, so the release workflow rehearses on it; wait for it and CI to be green. Merge it so that the commit itself lands on `main`, with a rebase or a fast-forward. Nothing else may merge into `main` between the plan and this merge: the plan records the commit it was made from, and `intentional tag --plan` refuses a release commit whose parent is another one. If `main` moved, close the pull request and start again from step 2 on the new `main`.

   ```sh
   git add -A && git commit -m "chore(release): $(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
   ```

4. On `main` at that commit, create the tags from the saved plan, check them, and push them. Push the tags by name, never from a branch other than `main`. The commands below are for 0.1.0; use the version step 2 gave.

   ```sh
   git switch main && git pull --ff-only
   git log -1 --format=%s   # chore(release): 0.1.0
   intentional tag --plan release-plan.json
   intentional verify 0.1.0
   git push origin 0.1.0 kynes-docs@0.1.0
   ```

5. Watch the run under **Actions → release**. When it is green, check the [GitHub release](https://github.com/wyrd-company/kynes/releases), `docker pull ghcr.io/wyrd-company/kynes:X.Y.Z`, and `brew install wyrd-company/tools/kynes` on a machine that has not installed it before. Run the `docker pull` without being logged in to `ghcr.io` (`docker logout ghcr.io` first), so that it proves the image is public.

   When the release run is green, **Actions → Publish to wyrd.foo** (`.github/workflows/publish-docs.yml`) starts by itself and publishes `docs/user` from the release tag to [wyrd.foo/docs/kynes](https://wyrd.foo/docs/kynes). Check that the page shows the new docs version. To publish the documentation alone, for example after a release of `kynes-docs` without `kynes`, run that workflow by hand and give it the docs tag, such as `kynes-docs@0.1.1`.

If a job fails for a passing reason, such as a runner or the network, rerun the failed jobs: the release step updates a release that already exists, the manifest step writes the same three tags again, and the formula step commits nothing when the formula is unchanged. The image jobs hand their digests to the manifest job in artifacts kept for one day, so after a day rerun both image jobs as well as the failed ones. If it fails because of the code or the workflow, including a refusal by the first job, rerunning cannot help: a rerun uses the workflow and the code of the tagged commit. Fix the cause in a pull request into `main` that also records a `patch` intent, and release that as the next version; never move or delete a tag that was pushed, and leave the failed version's changelog section as it is.

### What the release workflow needs

| What | Used by | For this repository |
|---|---|---|
| `GITHUB_TOKEN` with `contents: write` | `github-release` | Given by the workflow's `permissions`. |
| `GITHUB_TOKEN` with `packages: write` | `image`, `image-manifest` | Given by the workflow's `permissions`. The first push creates the package `ghcr.io/wyrd-company/kynes`, linked to this repository by the image's `org.opencontainers.image.source` label. The organisation is set so that a new package inherits its repository's visibility, so the package is public, as this repository is. After the first push, check that with an unauthenticated `docker pull`. |
| `FORMULAE_PUBLISH_KEY`, an organisation secret | `homebrew` | A deploy key with write access to `wyrd-company/homebrew-tools`, which checks out the tap and pushes the formula. |
| Runners `ubuntu-24.04`, `ubuntu-24.04-arm` and `macos-15` | every job | GitHub's hosted runners, free for a public repository. The Linux binaries are built on Ubuntu 24.04 and need its glibc, 2.39, or later; each run's summary says which version they need. |
| The `wyrd-company/intentional` action, 0.5.1 | `guard` | Downloads the `intentional` release from GitHub. |
| `WYRD_TOOLS_DOCS_PUBLISHER_APP_ID` and `WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY`, organisation secrets | `Publish to wyrd.foo` | The GitHub App that commits the documentation to [wyrd-company/wyrd.foo](https://github.com/wyrd-company/wyrd.foo). Both must be available to this repository. |

### Rehearsing a release

A pull request that changes the release workflow, its scripts, the Dockerfile, the toolchain or a lockfile runs the release workflow as a rehearsal that publishes nothing. It builds the three binaries and both images, runs the images, and installs the formula with Homebrew from the run's own archives on Linux and macOS; it skips the GitHub release, the registry login and the tap. `task test:release` tests the scripts on their own: the formula, rendered from sample checksums and checked with `brew style` and `brew audit` when Homebrew is installed, and the tag guard against tags it makes in a scratch repository.

## Checking dependencies for vulnerabilities

`.github/workflows/audit.yml` runs `cargo audit` and `pnpm audit` every day and when a lockfile changes. It is not part of `task check`, so a newly published advisory does not block an unrelated change. To accept an advisory that does not reach Kynes, ignore it by its id with the reason and a date to look again: in `.cargo/audit.toml` for `cargo audit`, and under `auditConfig.ignoreGhsas` in `ui/pnpm-workspace.yaml` for `pnpm audit`.
