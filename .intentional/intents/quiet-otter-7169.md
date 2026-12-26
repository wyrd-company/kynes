---
kynes: major
---

**Agent requests require a client name and secret.** The `kynes request` command from 0.1.4 and earlier stops working against the upgraded service. Installed copies of `kynes verify` and `kynes attenuate` still work without client credentials when they can reach the service.

Direct HTTP callers must change endpoints and headers. Submit to `POST /api/agent/requests` with the configured client's credentials in place of `POST /api/public/token-requests`. The session list, detail, approve and deny paths move from `/api/token-requests` and its subpaths to `/api/requests` and the corresponding subpaths. On every session `POST`, `PUT` and `DELETE` under `/api/`, including previews, send one `Kynes-Operator` header matching the signed-in operator.

**Before upgrading, [decide when to roll back](https://wyrd.foo/docs/kynes/run-the-service#decide-when-to-roll-back).** Review which tokens and revocations can survive a restore and have every operator keep their own rollback record as the guide describes.

1. Prepare a secret for each requesting workspace. [Check any existing OpenBao AppRole secret ID](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#check-an-existing-secret-id-first), [extend the policy](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#write-a-policy-for-the-service) and [create the client secrets](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#store-the-secret-of-each-client).
2. Stop the old service and back up `server.yml` and `kynes.db`. During either an upgrade or a rollback, online `kynes verify` exits `3` while the service is stopped. Keep the 0.1.4 image and [restrict access to the state directory](https://wyrd.foo/docs/kynes/run-the-service#restrict-an-existing-state-directory).
3. [Add the clients](https://wyrd.foo/docs/kynes/run-the-service#let-agents-submit-requests) and start the new service. It upgrades SQLite in place. Give any reverse proxy a timeout of at least 40 seconds for agents that wait. Save any text you need from unsaved drafts, then reload all open Kynes tabs before using them.
4. Once the service is healthy, upgrade requesting workspaces, [configure their credentials](https://wyrd.foo/docs/kynes/install#let-its-agents-submit-requests), and refresh installed copies of `kynes skill`. Confirm a new request shows its client name. Pending requests from 0.1.4 can still be approved, with the token handed to the agent manually.
