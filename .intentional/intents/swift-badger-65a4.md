---
kynes: patch
---

`BAO_TOKEN` and `VAULT_TOKEN` are now used only with the server that their own `BAO_ADDR` or `VAULT_ADDR` names: when that variable is set and another server is in effect, the service refuses to start instead of sending the token there.
