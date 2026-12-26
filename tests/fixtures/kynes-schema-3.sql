-- A database of schema version 3, as the commit dcd339c wrote it: its development service took three requests from the client `development`. alice approved one and
-- denied one, and one is pending. The pickup secret of each is `the pickup secret of the <pending|approved|denied> request`. Her key is gone, and the token grants nothing.
PRAGMA user_version = 3;
PRAGMA foreign_keys = OFF;
BEGIN TRANSACTION;
CREATE TABLE grant_names (
    position INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
) STRICT;
INSERT INTO "grant_names" VALUES(0,'merge');
INSERT INTO "grant_names" VALUES(1,'release');
CREATE TABLE operators (
    handle TEXT PRIMARY KEY,
    public_key TEXT NOT NULL,
    created INTEGER NOT NULL
) STRICT;
INSERT INTO "operators" VALUES('alice','ed25519/d74ae2e57f7f42dbd5f5538dbe3468d2124f9b30bc55337b1351fcbbc045228d',1798270329);
CREATE TABLE requests (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('token', 'voucher', 'template')),
    status TEXT NOT NULL CHECK (status IN ('pending', 'issuing', 'approved', 'denied', 'interrupted')),
    client TEXT,
    request TEXT NOT NULL,
    pickup_hash TEXT UNIQUE,
    submission_hash TEXT,
    created INTEGER NOT NULL,
    decided_by TEXT,
    decided_at INTEGER,
    token_id TEXT REFERENCES tokens (id),
    final_request TEXT
) STRICT;
INSERT INTO "requests" VALUES('b318e9591bd8da01c02d77cbcbeea7c0','token','pending','development','{"label":"Release kynes","subject":{"kind":"t3-thread","id":"lead"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":"2036-01-01T08:00:00Z"}','b318e9591bd8da01c02d77cbcbeea7c0b2c75a204b8de2516056091527addd9f','af05809d34bc127b5d02af8c7ce80b7c340279865731ceca0b446896eda35d40',1798270329,NULL,NULL,NULL,NULL);
INSERT INTO "requests" VALUES('6a191e95a9147737ae8ee216e4709cd9','token','approved','development','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":null}','6a191e95a9147737ae8ee216e4709cd9e312a257db77e0d343135f4b799dd85e','8f3c52ece8e652fd512f6d951271a254be51d88d6acf779653add6cd7abf09b0',1798270329,'alice',1798270329,'e096d6a20b16b2a3b53aacae7aa2ada4','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":null}');
INSERT INTO "requests" VALUES('1cf1b5c4765ac6c2b5f19cba5a752012','token','denied','development','{"label":"Denied before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[],"directives":[],"expires-at":null}','1cf1b5c4765ac6c2b5f19cba5a7520120052c37cfcb3cb3447de7deeb400a7ad','77544514a25ed896e6b1acf982af3cd83000f2fb04c4de320cd1f3ea28c30662',1798270329,'alice',1798270329,NULL,NULL);
CREATE TABLE tokens (
    id TEXT PRIMARY KEY,
    operator TEXT NOT NULL REFERENCES operators (handle),
    label TEXT NOT NULL,
    subject TEXT NOT NULL,
    request TEXT NOT NULL,
    token TEXT NOT NULL,
    revocation_id TEXT NOT NULL UNIQUE,
    issued INTEGER NOT NULL,
    expires INTEGER,
    revoked INTEGER
) STRICT;
INSERT INTO "tokens" VALUES('e096d6a20b16b2a3b53aacae7aa2ada4','alice','Approved before the upgrade','t3-thread:earlier','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":null}','kynes.alice.Et4CCvMBCgVreW5lcwoGaXNzdWVyCgVhbGljZQoFbGFiZWwKG0FwcHJvdmVkIGJlZm9yZSB0aGUgdXBncmFkZQoGaXNzdWVkCgdzdWJqZWN0Cgl0My10aHJlYWQKB2VhcmxpZXIKBWdyYW50CgVtZXJnZQoSd3lyZC1jb21wYW55L2t5bmVzCglkZWxlZ2FibGUYAyIJCgcIgAgSAhABIgoKCAiBCBIDGIIIIgoKCAiDCBIDGIQIIg0KCwiFCBIGIPnavdkGIg8KDQiGCBIDGIcIEgMYiAgiDwoNCIkIEgMYiggSAxiLCCIPCg0IjAgSAxiKCBIDGIsIEiQIABIg-rl5b9HmbunX5STht4rfMvQ2vqZemVGCBPENdPqb--IaQOvCe84fMMd_qymYsSlvoSxCKBgHzxfyf1aDZvKDwbq0JynXTaqO6BBxdejYr-vaXU5VbEuoytCi6Mdt5g46dQAiIgogdbZMBrWibIn-LgYmfgfEa0MdErMPCvUVfU7CEGz90QY=','ebc27bce1f30c77fab2998b1296fa12c42281807cf17f27f568366f283c1bab42729d74daa8ee8107175e8d8afebda5d4e556c4ba8cad0a2e8c76de60e3a7500',1798270329,NULL,NULL);
CREATE INDEX tokens_by_operator ON tokens (operator, issued);
CREATE INDEX requests_by_status ON requests (status, created);
COMMIT;
