---
kynes: major
---

The service accepts token requests only from clients it is configured with. A client is a place where agents run, such as a workspace, with a name and a secret of its own, and operators see which client each request came from.

Before you upgrade a service that signs in to OpenBao with an AppRole, [check its secret id](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#check-an-existing-secret-id-first). The guide for 0.1.4 and earlier wrote it to a file that every user of the host could read. Whoever has it can read operators' private keys, and with the policy below every client's secret too. The guide says how to replace it and revoke the old one.

To upgrade, list each client and the source of its secret under `clients` in `server.yml`, and give each workspace its name and secret in `credentials.yml`. [Let agents submit requests](https://wyrd.foo/docs/kynes/run-the-service#let-agents-submit-requests) has the steps. Both sides can read the secret from a file, a command or OpenBao. When the service reads it from OpenBao, its policy has to read the clients' path, as [Write a policy for the service](https://wyrd.foo/docs/kynes/keep-keys-in-openbao#write-a-policy-for-the-service) shows, or every submission answers `client-secret-unavailable`.

The `kynes request` of 0.1.4 and earlier no longer works with an upgraded service; `kynes verify` and `kynes attenuate` need no credentials, and installed copies keep working. Requests that are waiting stay, marked as not authenticated.
