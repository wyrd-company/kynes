-- A database written by the released kynes 0.1.4, as SQL: its `kynes serve` ran with a throwaway OpenBao and the stand-in sign-in provider, and its
-- `kynes request` submitted the requests. alice approved one and denied one, and two are pending. Her key is gone, and the token grants nothing.
PRAGMA user_version = 2;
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
INSERT INTO "operators" VALUES('alice','ed25519/1c24a745cfbfe495664f2f7d4ed477695ed0be49733a49e21073ca9e828413d8',1798254586);
CREATE TABLE token_requests (
    id TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('pending', 'issuing', 'approved', 'denied')),
    request TEXT NOT NULL,
    created INTEGER NOT NULL,
    decided_by TEXT,
    decided_at INTEGER,
    token_id TEXT REFERENCES tokens (id),
    final_request TEXT
) STRICT;
INSERT INTO "token_requests" VALUES('5502c44a3745ad6c55500f84099d915d','pending','{"label":"Release kynes","subject":{"kind":"t3-thread","id":"lead"},"operator-choice":{"delegable":true},"grants":[{"name":"release","value":"wyrd-company/kynes","delegable":false},{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":["Do not merge until CI is green"],"expires-at":"2036-01-01T08:00:00Z"}',1798254586,NULL,NULL,NULL,NULL);
INSERT INTO "token_requests" VALUES('a74a0e665143dff9264f97d42904706e','pending','{"label":"Too broad","subject":{"kind":"other","id":"script"},"operator-choice":null,"grants":[{"name":"release","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null}',1798254586,NULL,NULL,NULL,NULL);
INSERT INTO "token_requests" VALUES('f9a63ed8ce9aced98589f2435cd9a02d','approved','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null}',1798254586,'alice',1798254587,'a3170b9863d253c5509cc8b55766e366','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null}');
INSERT INTO "token_requests" VALUES('ccf0d10c3f10036b3340ae39e7d2d548','denied','{"label":"Denied before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"release","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null}',1798254587,'alice',1798254587,NULL,NULL);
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
INSERT INTO "tokens" VALUES('a3170b9863d253c5509cc8b55766e366','alice','Approved before the upgrade','t3-thread:earlier','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"earlier"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null}','kynes.alice.EsICCtcBCgVreW5lcwoGaXNzdWVyCgVhbGljZQoFbGFiZWwKG0FwcHJvdmVkIGJlZm9yZSB0aGUgdXBncmFkZQoGaXNzdWVkCgdzdWJqZWN0Cgl0My10aHJlYWQKB2VhcmxpZXIKBWdyYW50CgVtZXJnZQoSd3lyZC1jb21wYW55L2t5bmVzGAMiCQoHCIAIEgIQASIKCggIgQgSAxiCCCIKCggIgwgSAxiECCINCgsIhQgSBiD737zZBiIPCg0IhggSAxiHCBIDGIgIIg8KDQiJCBIDGIoIEgMYiwgSJAgAEiDx_Boq0pGHB334Sxht1SmY-tyK50xqNkOFONofIINMARpADIzOaHULdXjN5XhLjYL_YPXNGPrW8sKZw9AsRwo1nPj3WAICICbPOguDQhnknLKFrpbbgTePO0m4BQIA0lnvAyIiCiCTe06_HSgYEav2k55pw_CaPwxfS5uFhBwlJyPVHHe7JQ==','0c8cce68750b7578cde5784b8d82ff60f5cd18fad6f2c299c3d02c470a359cf8f75802022026cf3a0b834219e49cb285ae96db81378f3b49b8050200d259ef03',1798254587,NULL,NULL);
CREATE INDEX tokens_by_operator ON tokens (operator, issued);
CREATE INDEX token_requests_by_status ON token_requests (status, created);
COMMIT;
