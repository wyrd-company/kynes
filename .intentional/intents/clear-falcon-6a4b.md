---
kynes: patch
---

The agent skill now says how to point kynes at the service (KYNES_SERVICE_URL, --service-url or service-url in client.yml), that a T3 Code thread is named by its full id, colons included, and that a delegated token must stay with its recipient, with the service's address, so it can verify again. The new-token form sets the subject's kind when you paste what kynes whoami prints, so the token names the right holder.
