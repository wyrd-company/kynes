---
kynes: minor
---

A thread collects the token it asked for, and nobody copies or pastes it. `kynes request --wait` waits for the operator's decision and writes the token to a file, and `kynes collect` does the same for a request that was already submitted, again and again while the token is live. Only the machine that submitted a request can collect its token: knowing the request's id or review link is not enough. A thread can request a token for another thread, collect it and pass it on.

A request survives a lost answer, a stopped command and a restart of the service: the command sends the same submission again, the service stores it once, and `kynes collect` resumes from the id the command printed first.

When Kynes signs a token and cannot store it, the request stays in the operator's list with a button that stores the token, and signs nothing again. A request whose signing was interrupted when Kynes stopped is shown as interrupted, and the agent submits a new one. In 0.1.4 such a request disappeared from the list.

A request submitted before the upgrade has no secret to collect with, so its token is still copied to the agent.
