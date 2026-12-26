---
kynes: minor
---

An operator approves tokens in advance with a voucher: fixed terms, with a time limit, a number of tokens or both. A thread that has the voucher gets a token for itself or for another thread with `kynes request`, without waiting for a review, and may ask for fewer grants or a shorter life. A request beyond the terms or the limits is refused and never waits for a review. The service keeps only a hash of a voucher, and Kynes never prints one. A voucher counts as used by a request that is stored before its token is signed, so a stop of the service can waste a use and never adds one. Cancelling a voucher stops it at once, and can revoke every token it produced in the same step.
