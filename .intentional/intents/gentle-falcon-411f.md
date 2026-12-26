---
kynes: minor
---

Agents and operators can use the same approval flow for tokens, vouchers and templates.

- **Collect approvals from the command line.** An agent sends the operator a review link, waits for a decision with `--wait`, and collects the result itself. `kynes collect` resumes after a stopped command or service restart, and can restore a lost token while it is live. A request can name another thread as the token's holder. A duration supplied with `kynes request --ttl` now counts from signing. In 0.1.4 it counted from submission. A token that was signed but could not be stored can be stored without signing again. Signing interrupted by a service stop is shown as interrupted and needs a new request.
- **Reuse terms with templates.** Operators keep personal and team templates with revisions they can compare and restore. Templates can leave a value blank and include voucher limits. Agents can list team templates, request a token or voucher from one, and propose a template or a team revision for operator approval.
- **Approve several tokens with a voucher.** Operators can create a voucher or edit and approve one an agent proposes. A voucher fixes the terms for tokens and limits how many it can produce, when it can be used, or both. The holder can get a token for itself or another thread, and can ask for fewer grants or a shorter token lifetime. Operators can see each use, stop issuance and revoke the issued tokens together. An interrupted signing can spend a use without yielding a token.
