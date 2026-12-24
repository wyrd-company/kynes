---
kynes: patch
---

A configuration error no longer repeats what a file holds: it quotes no value and no name that is not a setting, reports YAML that does not parse by line and column only, and neither errors nor `config show` print the user name or password in a URL.
