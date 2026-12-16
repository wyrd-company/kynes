---
kynes: patch
---

The agent skill now says how to point kynes at the service (KYNES_SERVICE_URL, --service-url or service-url in client.yml) and that a delegated token must stay with its recipient so it can verify again. The new-token form sets the subject's kind when you paste what kynes whoami prints, so the token names the right holder.
