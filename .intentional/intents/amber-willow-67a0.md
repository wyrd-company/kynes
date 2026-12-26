---
kynes: minor
---

A time to live given as a duration counts from when the token is signed. This holds for the durations in the web interface and for `kynes request --ttl`, so the time an operator takes to review a request no longer shortens the token. The preview states the duration and shows its times as an example. Upgrade the service before the command line: an earlier service refuses a request with `--ttl` from this one.
