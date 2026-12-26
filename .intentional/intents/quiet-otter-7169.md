---
kynes: major
---

The service accepts token requests only from clients it is configured with. A client is a place where agents run, such as a workspace, with a name and a secret of its own, and operators see which client each request came from.

To upgrade, list each client and the source of its secret under `clients` in `server.yml`, and give each workspace its name and secret in `credentials.yml`. Both sides can read the secret from a file, a command or OpenBao. The `kynes request` of 0.1.4 and earlier no longer works with an upgraded service; `kynes verify` and `kynes attenuate` need no credentials, and installed copies keep working. Requests that are waiting stay, marked as not authenticated.
