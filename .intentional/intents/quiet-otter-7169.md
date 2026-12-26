---
kynes: major
---

**Agent requests require a client name and secret.** The `kynes request` command from 0.1.4 and earlier stops working against the upgraded service. Installed copies of `kynes verify` and `kynes attenuate` keep working without credentials.

1. Prepare a separate secret for each requesting workspace. If the service uses an OpenBao AppRole, [check and, if needed, replace its existing secret ID](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#check-an-existing-secret-id-first) before widening the policy.
2. Stop the old service and back up `server.yml` and `kynes.db`. Keep the 0.1.4 image for rollback and [restrict access to the state directory](https://wyrd.foo/docs/kynes/run-the-service#restrict-an-existing-state-directory).
3. [Add the clients](https://wyrd.foo/docs/kynes/run-the-service#let-agents-submit-requests) and start the new service. It upgrades SQLite in place. Give any reverse proxy a timeout of at least 40 seconds for agents that wait. Reload open Kynes tabs before using them. Reloading discards unsaved edits.
4. Once the service is healthy, upgrade the requesting workspaces, [configure their credentials](https://wyrd.foo/docs/kynes/install#let-its-agents-submit-requests), and refresh installed copies of `kynes skill`. Confirm a new request shows its client name. Pending requests from 0.1.4 can still be approved, with the token handed to the agent manually.

Read the [upgrade and rollback guide](https://wyrd.foo/docs/kynes/run-the-service#upgrade) before signing on the new service. Restoring the backup revives tokens revoked since it was taken. Tokens signed since then can still verify but have no entry to revoke on the restored service. Decisions revert, and subsequent requests, templates, vouchers and their history disappear. Before going back, record decisions and revocations so you can account for them and reapply the revocations you can. Requesting workspaces need their 0.1.4 CLI again after rollback.
