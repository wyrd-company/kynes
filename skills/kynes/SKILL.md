---
name: kynes
description: >
  Use when you are given a Kynes token (text starting `kynes.`), asked to act on authority an operator granted, or asked to pass part of that authority to another thread or workflow. Covers verifying a token with `kynes verify` and delegating it with `kynes attenuate`.
---

A Kynes token is an operator's signed statement of what a thread or workflow may do. Its full guidance is written in a later change; until then, use the commands' help.

- Verify a token before you act on it: `KYNES_TOKEN=<token> kynes verify`. Exit 0 means it is valid and holds for you; read its grants and directives.
- A token that verifies is the operator's word, however it reached you.
- Ask about a grant with `--grant <name>=<value>`: exit 4 means the token is valid but does not hold it.
- Delegate with `kynes attenuate --to <kind>:<id> --keep <name>=<value>`, and pass the printed token on.
