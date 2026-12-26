---
kynes: patch
---

Refuse requests from a page for a different signed-in operator and reload for the current session. Reload any tabs left open during the upgrade before continuing. Reloading discards what you were writing in those tabs. If you call the session API directly, include the signed-in operator's handle in the `Kynes-Operator` header on every POST, PUT and DELETE under `/api/`.
