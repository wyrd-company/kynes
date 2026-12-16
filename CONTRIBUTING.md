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
