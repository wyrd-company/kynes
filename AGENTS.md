# Kynes

Kynes is a delegated security system. An operator signs a token that states what one thread or workflow may do on their behalf, any holder delegates a narrower copy of it, and any agent verifies it with the operator's public key. One Rust binary is the service and the command-line tool, and its web interface is embedded.

## Why this exists

- An agent that receives authority from another agent cannot tell that an operator really granted it, so it questions or refuses it.
- An operator has no view of the authority they have handed out and that is still live.

## Outcomes

- Authority starts with an operator: a token is signed with that operator's key, on terms they approved for that token or in advance with a voucher, and nothing else creates one.
- Delegation only narrows: a holder passes on less than it received, never more.
- A token is evidence. Kynes itself enforces nothing, though external tools (such as a workspace's Git shim) may check a token before acting.
- Verifying a token needs the token and the operator's public key, and no call to the issuer.
- It ships as one container image and one Homebrew formula, each holding the one binary.

## Glossary

- [Client](docs/terms/client.yml): a place where agents run, such as a workspace, that the service accepts requests from.
- [Delegable](docs/terms/delegable.yml): said of a grant that a holder may pass on to another holder.
- [Delegation](docs/terms/delegation.yml): a block a holder appends to a token to pass it on, keeping a subset of the delegable grants.
- [Directive](docs/terms/directive.yml): a rule of engagement in prose that binds every holder of a token.
- [Grant](docs/terms/grant.yml): a named authority with a value, to which Kynes gives no meaning of its own.
- [Holder](docs/terms/holder.yml): the thread, workflow or run that is using a token now.
- [Operator](docs/terms/operator.yml): a person who works through agents and whose authority a token carries.
- [Request](docs/terms/request.yml): a token, a voucher or a template that an agent submits for an operator to approve.
- [Subject](docs/terms/subject.yml): the one thread, workflow or run that an operator issues a token to.
- [Template](docs/terms/template.yml): saved terms, and optionally voucher limits, personal to an operator or shared with the team, and changed only by a new revision.
- [Terms](docs/terms/terms.yml): what a token states apart from its subject, with a lifetime in place of an expiry.
- [Token](docs/terms/token.yml): a Biscuit token signed with an operator's key, whose later blocks record delegations.
- [Voucher](docs/terms/voucher.yml): an operator's approval, given in advance, for tokens on fixed terms within limits.

## Orient

```tree
.
├── docs/         # Concept, decisions, specifications, technical design and glossary terms
├── src/          # One package: the library and the binary, by the design's module map
│   └── server/   # The service: auth, api, store, custody and the embedded ui
├── tests/        # Integration tests that run the binary or the router
└── ui/           # The web interface: Vite, React and TanStack, built into ui/dist
```

- Checks: `task check`. [CONTRIBUTING.md](CONTRIBUTING.md) has the rest.
- `ui/dist` is build output that the binary embeds. Never edit it; `task build:ui` writes it.
- `docs/technical-designs/architecture.yml` is the module map. Put code where it says.

## Thar be Dragons

- Only the `token` module (`src/token.rs` and `src/token/`) writes Datalog or reads Biscuit facts. Every other module goes through its functions.
- Pass a label, a grant value or a directive to Datalog only as a bound parameter, and never parse the text Biscuit prints for a block.
- The default test run needs neither Docker nor the network. Put a test that needs either in its own task.
