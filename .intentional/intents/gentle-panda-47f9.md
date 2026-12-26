---
kynes: patch
---

The operator interface keeps decisions tied to the signed-in operator.

- Refuse changes and previews from a page for a different signed-in operator and load the current session. Direct session API clients send the operator's handle in `Kynes-Operator` on every POST, PUT and DELETE under `/api/`.
- Mark hidden characters and spaces in terms and previews. Use the copy button when the exact text matters. Keep destructive actions apart, move focus to the preview, and keep the Requests count clear of the active underline.
- Show the result of voucher cancellation and help operators find a voucher when creation's answer is lost.
- Keep new container state directories private and stop the service cleanly as soon as it reports that it is listening.
