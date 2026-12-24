---
kynes: patch
---

A configuration error no longer repeats what a file holds: it quotes no value, apart from a valid OpenBao address, and no name that is not a setting, and reports YAML that does not parse by line and column only. Configuration errors and `config show` no longer print the user name or password of a URL setting.
