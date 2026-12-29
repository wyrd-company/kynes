-- A database written by the released kynes 0.2.0, as SQL: its development service took requests from the client `development`, and alice decided them. The pickup secret of
-- each is `the pickup secret of the <pending|approved|denied|voucher|presented> request`. The voucher has two uses, and the presented request is one. Her key is gone, and the tokens grant nothing.
PRAGMA user_version = 4;
PRAGMA foreign_keys = OFF;
BEGIN TRANSACTION;
CREATE TABLE operators (
    handle TEXT PRIMARY KEY,
    public_key TEXT NOT NULL,
    created INTEGER NOT NULL
) STRICT;
INSERT INTO operators VALUES('alice','ed25519/b55f8b05766cc5e989d7adae4f1fb9f0e575b66d36f747a2afcf38bda2202039',1798576182);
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
INSERT INTO tokens VALUES('bbf19ad4e9113f1994b5f47dc0579559','alice','Approved before the upgrade','t3-thread:lead-thread','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"lead-thread"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":"2036-01-01T08:00:00Z","lifetime-seconds":null}','kynes.alice.EqcDCrwCCgVreW5lcwoGaXNzdWVyCgVhbGljZQoFbGFiZWwKG0FwcHJvdmVkIGJlZm9yZSB0aGUgdXBncmFkZQoGaXNzdWVkCgdzdWJqZWN0Cgl0My10aHJlYWQKC2xlYWQtdGhyZWFkCgVncmFudAoFbWVyZ2UKEnd5cmQtY29tcGFueS9reW5lcwoJZGVsZWdhYmxlCgdleHBpcmVzCgF0GAMiCQoHCIAIEgIQASIKCggIgQgSAxiCCCIKCggIgwgSAxiECCINCgsIhQgSBiC2sNDZBiIPCg0IhggSAxiHCBIDGIgIIg8KDQiJCBIDGIoIEgMYiwgiDwoNCIwIEgMYiggSAxiLCCINCgsIjQgSBiCAn5PhBzIoCiYKAggbEgcIBRIDCI4IGhcKBQoDCI4ICggKBiCAn5PhBwoEGgIIAhIkCAASIDbgWH3nykLqRK_VHJ733ChrAW6HQCLjSDoGhgbnAyVMGkB5Lq5K4W5uAlFMLzaveqBK8ts9W-c-j_wh9LrrT3Da7wIyxq5t1GvDSls4i6x2vhZTKvmV_9h2E05kVgMuP30GIiIKIH3BYSwcKYwVmDwfu2N7JYkXvKdfkGkP03MVfvqxmYH2','792eae4ae16e6e02514c2f36af7aa04af2db3d5be73e8ffc21f4baeb4f70daef0232c6ae6dd46bc34a5b388bac76be16532af995ffd876134e6456032e3f7d06',1798576182,2082787200,NULL);
INSERT INTO tokens VALUES('876a50f1512d88201a205020913dc2a4','alice','Revoked before the upgrade','t3-thread:lead-thread','{"label":"Revoked before the upgrade","subject":{"kind":"t3-thread","id":"lead-thread"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":"2036-01-01T08:00:00Z","lifetime-seconds":null}','kynes.alice.EqYDCrsCCgVreW5lcwoGaXNzdWVyCgVhbGljZQoFbGFiZWwKGlJldm9rZWQgYmVmb3JlIHRoZSB1cGdyYWRlCgZpc3N1ZWQKB3N1YmplY3QKCXQzLXRocmVhZAoLbGVhZC10aHJlYWQKBWdyYW50CgVtZXJnZQoSd3lyZC1jb21wYW55L2t5bmVzCglkZWxlZ2FibGUKB2V4cGlyZXMKAXQYAyIJCgcIgAgSAhABIgoKCAiBCBIDGIIIIgoKCAiDCBIDGIQIIg0KCwiFCBIGILaw0NkGIg8KDQiGCBIDGIcIEgMYiAgiDwoNCIkIEgMYiggSAxiLCCIPCg0IjAgSAxiKCBIDGIsIIg0KCwiNCBIGIICfk-EHMigKJgoCCBsSBwgFEgMIjggaFwoFCgMIjggKCAoGIICfk-EHCgQaAggCEiQIABIgFfkf5-L_Dpzir-zAP4ecmpgmJ5bRj9MW3uPSgbkFxNQaQEx0nll9fRCHQ86WaoS02pgcYhIQw0SNkiGow2BBlHCILY9zwH170inzcnBqrZvT-8pD80nI90Pg9o0re1bBhQ8iIgog_bgc5GBn2V4ek4NpzRLJjv3JggdiWWzkHolEC4xfKEc=','4c749e597d7d108743ce966a84b4da981c621210c3448d9221a8c360419470882d8f73c07d7bd229f372706aad9bd3fbca43f349c8f743e0f68d2b7b56c1850f',1798576182,2082787200,1798576182);
INSERT INTO tokens VALUES('e269f7f47d7fe64f12f5b9f9cfdd12f9','alice','Nightly','t3-thread:lead-thread','{"label":"Nightly","subject":{"kind":"t3-thread","id":"lead-thread"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null,"lifetime-seconds":null}','kynes.alice.ErICCscBCgVreW5lcwoGaXNzdWVyCgVhbGljZQoFbGFiZWwKB05pZ2h0bHkKBmlzc3VlZAoHc3ViamVjdAoJdDMtdGhyZWFkCgtsZWFkLXRocmVhZAoFZ3JhbnQKBW1lcmdlChJ3eXJkLWNvbXBhbnkva3luZXMYAyIJCgcIgAgSAhABIgoKCAiBCBIDGIIIIgoKCAiDCBIDGIQIIg0KCwiFCBIGILaw0NkGIg8KDQiGCBIDGIcIEgMYiAgiDwoNCIkIEgMYiggSAxiLCBIkCAASIBbcZ4E8kaGuT99IXUEHj3kttfpxZSKJmPTjZxPVbN5yGkAIhPMj30yTxyPas2mo29C1LVq-7dfC9jcYMzbHOW_umJi5rtnkBSQPLGlUAIb_AbGFtvGEF7-BA-zWEGfsGNEAIiIKIBb0HHvy-yjL9gZPxXPhy5KPVVYaHvn0GsoLyTAUxh2R','0884f323df4c93c723dab369a8dbd0b52d5abeedd7c2f637183336c7396fee9898b9aed9e405240f2c69540086ff01b185b6f18417bf8103ecd61067ec18d100',1798576182,NULL,NULL);
CREATE TABLE grant_names (
    position INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
) STRICT;
INSERT INTO grant_names VALUES(0,'merge');
INSERT INTO grant_names VALUES(1,'release');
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
, presented_voucher_id TEXT REFERENCES vouchers (id), voucher_hash TEXT, voucher_id TEXT REFERENCES vouchers (id)) STRICT;
INSERT INTO requests VALUES('b318e9591bd8da01c02d77cbcbeea7c0','token','pending','development','{"directives":[],"expires-at":"2036-01-01T08:00:00Z","grants":[{"delegable":true,"name":"merge","value":"wyrd-company/kynes"}],"label":"Pending before the upgrade","lifetime-seconds":null,"operator-choice":null,"subject":{"id":"lead-thread","kind":"t3-thread"}}','b318e9591bd8da01c02d77cbcbeea7c0b2c75a204b8de2516056091527addd9f','038c394dd6e0fc99a424c9dc3e2d0608a2e9c9d48a07acffea203cf6ff3db3f9',1798576182,NULL,NULL,NULL,NULL,NULL,NULL,NULL);
INSERT INTO requests VALUES('6a191e95a9147737ae8ee216e4709cd9','token','approved','development','{"directives":[],"expires-at":"2036-01-01T08:00:00Z","grants":[{"delegable":true,"name":"merge","value":"wyrd-company/kynes"}],"label":"Approved before the upgrade","lifetime-seconds":null,"operator-choice":null,"subject":{"id":"lead-thread","kind":"t3-thread"}}','6a191e95a9147737ae8ee216e4709cd9e312a257db77e0d343135f4b799dd85e','f62c219c038900e46e57bf0910f87094718271e6f114645471905ce4a597ca02',1798576182,'alice',1798576182,'bbf19ad4e9113f1994b5f47dc0579559','{"label":"Approved before the upgrade","subject":{"kind":"t3-thread","id":"lead-thread"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":true}],"directives":[],"expires-at":"2036-01-01T08:00:00Z","lifetime-seconds":null}',NULL,NULL,NULL);
INSERT INTO requests VALUES('1cf1b5c4765ac6c2b5f19cba5a752012','token','denied','development','{"directives":[],"expires-at":"2036-01-01T08:00:00Z","grants":[{"delegable":true,"name":"merge","value":"wyrd-company/kynes"}],"label":"Denied before the upgrade","lifetime-seconds":null,"operator-choice":null,"subject":{"id":"lead-thread","kind":"t3-thread"}}','1cf1b5c4765ac6c2b5f19cba5a7520120052c37cfcb3cb3447de7deeb400a7ad','85c63762f0cc08852f9b0c4d2b7519f71a386caeae1fa2220569bc9ef0c690e9',1798576182,'alice',1798576182,NULL,NULL,NULL,NULL,NULL);
INSERT INTO requests VALUES('f17fa0da8a4709f9e8c39b825034a172','voucher','approved','development','{"directives":[],"grants":[],"label":"Nightly","lifetime-seconds":null,"limits":{"max-tokens":3,"valid-for-seconds":null},"operator-choice":null,"requested-by":{"id":"lead-thread","kind":"t3-thread"}}','f17fa0da8a4709f9e8c39b825034a172b5d095e7a69e823cf8fd34c7cf7485a2','1a7adcd25027ce3adf75d2d65fde628d0369e07d76eabc742458b7bf9319d979',1798576182,'alice',1798576182,NULL,'{"label":"Nightly","operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"lifetime-seconds":null,"limits":{"valid-for-seconds":null,"max-tokens":2}}',NULL,'fcb5504016f476daff9a2001808c18c33e0274b70f5bf4bd926f8780490abf18','26e3e28d92917ff77dee83751ad6676f');
INSERT INTO requests VALUES('8ee6ffcccbf45cc662cc166aef18b062','token','approved','development','{"label":"Nightly","subject":{"kind":"t3-thread","id":"lead-thread"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null,"lifetime-seconds":null}','8ee6ffcccbf45cc662cc166aef18b062fb45a1574d52b12eef0bf05fdf04507b','af3ddf4f06e38c156944237a3628d85b8cc2aef3e78b24dbdbf6936b44480683',1798576182,'alice',1798576182,'e269f7f47d7fe64f12f5b9f9cfdd12f9','{"label":"Nightly","subject":{"kind":"t3-thread","id":"lead-thread"},"operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"expires-at":null,"lifetime-seconds":null}','26e3e28d92917ff77dee83751ad6676f',NULL,NULL);
CREATE TABLE templates (
    id TEXT PRIMARY KEY,
    owner TEXT,
    name TEXT NOT NULL
) STRICT;
INSERT INTO templates VALUES('98f37692f5f7089820fd068a31ec55ea',NULL,'release');
INSERT INTO templates VALUES('db631d74577db117de1cfa2a0f519ab8','alice','mine');
CREATE TABLE template_revisions (
    template_id TEXT NOT NULL REFERENCES templates (id) ON DELETE CASCADE,
    number INTEGER NOT NULL CHECK (number >= 1),
    content TEXT NOT NULL,
    author TEXT NOT NULL,
    created INTEGER NOT NULL,
    request_id TEXT REFERENCES requests (id),
    PRIMARY KEY (template_id, number)
) STRICT;
INSERT INTO template_revisions VALUES('98f37692f5f7089820fd068a31ec55ea',1,'{"label":"Release, first","operator-choice":null,"grants":[{"name":"merge","value":null,"delegable":false}],"directives":[],"lifetime-seconds":null,"limits":null}','alice',1798576182,NULL);
INSERT INTO template_revisions VALUES('98f37692f5f7089820fd068a31ec55ea',2,'{"label":"Release, second","operator-choice":null,"grants":[{"name":"merge","value":null,"delegable":false}],"directives":[],"lifetime-seconds":null,"limits":null}','alice',1798576182,NULL);
INSERT INTO template_revisions VALUES('db631d74577db117de1cfa2a0f519ab8',1,'{"label":"Personal","operator-choice":null,"grants":[],"directives":[],"lifetime-seconds":null,"limits":null}','alice',1798576182,NULL);
CREATE TABLE vouchers (
    id TEXT PRIMARY KEY,
    operator TEXT NOT NULL REFERENCES operators (handle),
    secret_hash TEXT NOT NULL UNIQUE,
    content TEXT NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER,
    max_tokens INTEGER CHECK (max_tokens >= 1),
    cancelled INTEGER
) STRICT;
INSERT INTO vouchers VALUES('26e3e28d92917ff77dee83751ad6676f','alice','fcb5504016f476daff9a2001808c18c33e0274b70f5bf4bd926f8780490abf18','{"label":"Nightly","operator-choice":null,"grants":[{"name":"merge","value":"wyrd-company/kynes","delegable":false}],"directives":[],"lifetime-seconds":null,"limits":{"valid-for-seconds":null,"max-tokens":2}}',1798576182,NULL,2,NULL);
CREATE INDEX tokens_by_operator ON tokens (operator, issued);
CREATE INDEX requests_by_status ON requests (status, created);
CREATE UNIQUE INDEX team_template_names ON templates (name) WHERE owner IS NULL;
CREATE UNIQUE INDEX personal_template_names ON templates (owner, name) WHERE owner IS NOT NULL;
CREATE INDEX vouchers_by_operator ON vouchers (operator, created);
CREATE UNIQUE INDEX requests_by_voucher_hash ON requests (voucher_hash) WHERE voucher_hash IS NOT NULL;
CREATE UNIQUE INDEX requests_by_created_voucher ON requests (voucher_id) WHERE voucher_id IS NOT NULL;
CREATE INDEX requests_by_presented_voucher ON requests (presented_voucher_id);
CREATE INDEX requests_by_token ON requests (token_id);
COMMIT;
