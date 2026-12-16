# Kynes

A delegated security system.

Kynes lets an operator who works through agents sign a token that states what one thread or workflow may do on their behalf, and lets any agent check that token and pass a narrower copy on to the agents it delegates to.

Kynes 0.1.0 is not released yet, so there is nothing to install. The installation steps and a quickstart arrive with the release.

## Features

- An operator signs in, creates a keypair and signs a token for one subject, with grants, directives and an optional time to live.
- Any holder delegates a token by keeping a subset of its grants, and never adds to what it received.
- Anyone verifies a token with the operator's public key alone, and reads who granted what to whom.
- An operator sees their live tokens and revokes one, together with every token delegated from it.
- One binary is both the service and the command-line tool. A skill that ships with it tells an agent what a valid token means.

A token is evidence and enforces nothing. [`docs/concepts/kynes.yml`](docs/concepts/kynes.yml) describes the idea, and [`docs/`](docs) holds the specifications and the design.

## Credits

- [Eclipse Biscuit](https://www.biscuitsec.org) for the token format.
- [Xolotl](https://github.com/wyrd-company/xolotl), whose repository layout and release process Kynes follows.
