//! Vouchers, through the HTTP interface: what one yields and to whom, how its limits hold when requests race and when signing or storing fails, what cancelling it leaves, and where its text is not. Stopping the service at each step is in `tests/collect/vouchers.rs`.

#[path = "support/harness.rs"]
mod harness;
mod support;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use harness::{Answer, Harness, OTHER, Pickup, Session, WORKSPACE, public_key};
use kynes::server::Clock;
use kynes::server::custody::{BoxFuture, Custody, CustodyError, Memory, SignError, Signed, ToSign};
use kynes::server::store::FILE_NAME;
use kynes::token::{self, Context, PublicKey, Verification};
use serde_json::{Value, json};
use tokio::sync::Notify;

// The service, and a voucher.

/// What a signature meets, in place of succeeding at once.
enum Meets {
    /// It waits until it is let go, before the token is signed or after.
    Wait { signed: bool },
    /// The key store fails, once it is let go when it waits.
    Outage { waits: bool },
    /// The key store holds no key for the operator.
    NoKey,
}

/// Keys in memory, and what the next signatures meet.
#[derive(Default)]
struct Keys {
    memory: Memory,
    signed: AtomicUsize,
    next: Mutex<VecDeque<Meets>>,
    waits: Notify,
    go: Notify,
}

impl Keys {
    fn then(&self, next: impl IntoIterator<Item = Meets>) {
        self.next.lock().unwrap().extend(next);
    }

    async fn wait(&self) {
        self.waits.notify_one();
        self.go.notified().await;
    }

    /// Returns once a signature waits.
    async fn waiting(&self) {
        let waits = tokio::time::timeout(std::time::Duration::from_secs(10), self.waits.notified());
        waits.await.expect("a signature is asked for");
    }

    fn signed(&self) -> usize {
        self.signed.load(Ordering::SeqCst)
    }
}

impl Custody for Keys {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        self.memory.create(operator)
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a ToSign, clock: &'a Clock) -> BoxFuture<'a, Result<Signed, SignError>> {
        Box::pin(async move {
            let meets = self.next.lock().unwrap().pop_front();
            match meets {
                Some(Meets::Outage { waits }) => {
                    if waits {
                        self.wait().await;
                    }
                    return Err(SignError::Custody(CustodyError("the key store is down".to_owned())));
                }
                Some(Meets::NoKey) => return Err(SignError::NoKeypair),
                Some(Meets::Wait { signed: false }) => self.wait().await,
                _ => {}
            }
            let signed = self.memory.sign(operator, request, clock).await;
            self.signed.fetch_add(usize::from(signed.is_ok()), Ordering::SeqCst);
            if let Some(Meets::Wait { signed: true }) = meets {
                self.wait().await;
            }
            signed
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        self.memory.check()
    }
}

/// A service with the operator `alice`, who has a keypair.
struct Bench {
    harness: Harness,
    keys: Arc<Keys>,
    alice: Session,
}

struct Voucher {
    id: String,
    text: String,
}

/// The terms of the acceptance scenario, with what `limits` holds.
fn release(limits: Value) -> Value {
    json!({
        "label": "Kynes release night",
        "operator-choice": { "delegable": true },
        "grants": [
            { "name": "merge", "value": "wyrd-company/kynes", "delegable": true },
            { "name": "release", "value": "wyrd-company/kynes", "delegable": false },
        ],
        "directives": ["Do not merge until CI is green"],
        "lifetime-seconds": 28_800,
        "limits": limits,
    })
}

/// `content` with the fields of `more` in place of its own.
fn with(content: &Value, more: Value) -> Value {
    let mut content = content.clone();
    content.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    content
}

/// What a thread submits to use a voucher, without the pickup hash that makes it one request.
fn presents(voucher: &str, more: Value) -> Value {
    with(&json!({ "voucher": voucher, "subject": { "kind": "t3-thread", "id": "lead-thread" } }), more)
}

fn grant(name: &str, value: &str, delegable: bool) -> Value {
    json!({ "name": name, "value": value, "delegable": delegable })
}

impl Bench {
    async fn new() -> Bench {
        Bench::open(tempfile::tempdir().unwrap(), Arc::default()).await
    }

    async fn open(state: tempfile::TempDir, keys: Arc<Keys>) -> Bench {
        let harness = Harness::with_custody(state, keys.clone());
        let alice = harness.sign_in("alice").await;
        harness.call(Method::POST, "/api/key", Some(&alice), None).await;
        Bench { harness, keys, alice }
    }

    async fn voucher(&self, terms: &Value) -> Voucher {
        let created = self.harness.post("/api/vouchers", &self.alice, terms.clone()).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        Voucher { id: text(&created.body["voucher"]["id"]), text: text(&created.body["text"]) }
    }

    /// Submits a request that presents `voucher`, narrowed by `more`.
    async fn present(&self, voucher: &Voucher, more: Value) -> (Pickup, Answer) {
        let pickup = Pickup::new();
        let answer = self.harness.submit_body(&pickup.submission(&presents(&voucher.text, more))).await;
        assert!(!answer.text.contains(secret(voucher)), "{}", answer.text);
        (pickup, answer)
    }

    /// As [`Bench::present`], and it has to be approved.
    async fn token(&self, voucher: &Voucher, more: Value) -> Pickup {
        let (pickup, answer) = self.present(voucher, more).await;
        assert_eq!((answer.status, &answer.body["status"]), (StatusCode::CREATED, &json!("approved")), "{}", answer.text);
        pickup
    }

    async fn entry(&self, voucher: &Voucher) -> Value {
        let answer = self.harness.get(&format!("/api/vouchers/{}", voucher.id), Some(&self.alice)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        assert!(!answer.text.contains(secret(voucher)), "{}", answer.text);
        answer.body
    }

    /// The voucher's state, how much of it is used, and the state of each token it produced.
    async fn standing(&self, voucher: &Voucher) -> (String, i64, Vec<String>) {
        let entry = self.entry(voucher).await;
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let tokens = entry["tokens"].as_array().unwrap().iter().map(|token| text(&token["state"])).collect();
        (text(&entry["state"]), entry["tokens-used"].as_i64().unwrap(), tokens)
    }

    async fn cancel(&self, voucher: &Voucher, body: Option<Value>) -> Answer {
        self.harness.call(Method::POST, &format!("/api/vouchers/{}/cancel", voucher.id), Some(&self.alice), body).await
    }

    /// Runs `meanwhile` while another connection holds the database, so that whatever is sent before has to wait for its turn.
    async fn while_the_database_is_busy(&self, meanwhile: impl FnOnce()) {
        let database = self.database();
        database.execute_batch("BEGIN IMMEDIATE").unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        meanwhile();
        database.execute_batch("ROLLBACK").unwrap();
    }

    fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.harness.state_dir.path().join(FILE_NAME)).unwrap()
    }

    /// The status of every request there is, whoever may see it.
    fn requests(&self) -> Vec<String> {
        let database = self.database();
        let mut statement = database.prepare("SELECT status FROM requests ORDER BY created, rowid").unwrap();
        statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
    }

    /// What the token that `pickup` collects states, once it verifies.
    async fn collected(&self, pickup: &Pickup) -> Verification {
        let collected = self.harness.collect(pickup, 0).await;
        assert_eq!(collected.body["status"], "approved", "{}", collected.text);
        self.verify(collected.body["token"].as_str().unwrap()).await
    }

    async fn verify(&self, text: &str) -> Verification {
        let operator = token::operator_of(text).unwrap();
        let published = self.harness.get(&format!("/api/public/operators/{operator}"), None).await;
        let keys = HashMap::from([(operator.to_owned(), public_key(published.body["public-key"].as_str().unwrap()))]);
        let revoked = self.harness.get("/api/public/revocations", None).await.body["revoked"].clone();
        let revoked = serde_json::from_value(revoked).unwrap();
        token::verify(text, &Context { now: self.harness.now(), keys: &keys, revoked: Some(revoked), holder: None, asked: Vec::new() })
    }

    /// Nothing on disk holds the text of `voucher`, or its secret.
    fn assert_kept_out(&self, voucher: &Voucher) {
        for entry in std::fs::read_dir(self.harness.state_dir.path()).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.windows(43).any(|window| window == secret(voucher).as_bytes()), "{}", path.display());
        }
    }
}

/// The part of a voucher's text that is random.
fn secret(voucher: &Voucher) -> &str {
    voucher.text.strip_prefix("kynes-voucher.").unwrap()
}

/// What a token holds, with a `*` after what may be passed on.
fn holds(token: &Verification) -> Vec<String> {
    token.grants.iter().map(|entry| format!("{}{}", entry.grant, if entry.delegable { "*" } else { "" })).collect()
}

/// The status, the code and the field of an answer.
fn refusal(answer: &Answer) -> (u16, String, String) {
    let text = |field: &str| answer.body[field].as_str().unwrap_or_default().to_owned();
    (answer.status.as_u16(), text("code"), text("field"))
}

fn rfc3339(at: time::OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339).unwrap()
}

fn refused(status: u16, code: &str, field: &str) -> (u16, String, String) {
    (status, code.to_owned(), field.to_owned())
}

fn standing(state: &str, used: i64, tokens: &[&str]) -> (String, i64, Vec<String>) {
    (state.to_owned(), used, tokens.iter().map(|token| token.to_string()).collect())
}

const APPROVED: StatusCode = StatusCode::CREATED;

// Creating one.

#[tokio::test]
async fn an_operator_creates_a_voucher_and_sees_its_text_once() {
    let bench = Bench::new().await;
    let harness = &bench.harness;
    let terms = release(json!({ "valid-for-seconds": 3600, "max-tokens": 3 }));
    let preview = harness.post("/api/vouchers/preview", &bench.alice, terms.clone()).await;
    assert_eq!((preview.status, &preview.body["lifetime-seconds"]), (StatusCode::OK, &json!(28_800)), "{}", preview.text);
    let datalog = preview.body["datalog"].as_str().unwrap();
    for stated in ["Kynes release night", "\"example\"", "2026-12-16T16:00:00Z", "Do not merge until CI is green"] {
        assert!(datalog.contains(stated), "{stated}: {datalog}");
    }
    assert_eq!(harness.get("/api/vouchers?state=all", Some(&bench.alice)).await.body, json!({ "vouchers": [] }), "it stores nothing");

    let created = harness.post("/api/vouchers", &bench.alice, terms.clone()).await;
    assert_eq!((created.status, &created.headers["cache-control"]), (StatusCode::CREATED, &"no-store".parse().unwrap()));
    let entry = json!({
        "id": created.body["voucher"]["id"],
        "label": terms["label"],
        "operator-choice": terms["operator-choice"],
        "grants": terms["grants"],
        "directives": terms["directives"],
        "lifetime-seconds": 28_800,
        "limits": { "expires-at": "2026-12-16T09:00:00Z", "valid-for-seconds": 3600, "max-tokens": 3 },
        "created-at": "2026-12-16T08:00:00Z",
        "cancelled-at": null,
        "state": "live",
        "tokens-used": 0,
        "tokens": [],
        "request-id": null,
        "requested-by": null,
    });
    let voucher = Voucher { id: entry["id"].as_str().unwrap().to_owned(), text: created.body["text"].as_str().unwrap().to_owned() };
    assert_eq!(created.body, json!({ "voucher": entry, "text": voucher.text }));
    assert_eq!(bench.entry(&voucher).await, entry);
    for query in ["", "?state=live", "?state=all"] {
        let listed = harness.get(&format!("/api/vouchers{query}"), Some(&bench.alice)).await;
        assert_eq!(listed.body, json!({ "vouchers": [entry] }));
    }
    bench.assert_kept_out(&voucher);
    assert_ne!(bench.voucher(&terms).await.text, voucher.text);
    assert_eq!(harness.get("/api/vouchers?state=used", Some(&bench.alice)).await.code(), "bad-request");

    // A time that is given as one is stored in UTC, to the second, and no limit it does not have is stated.
    for (limits, stated) in [
        (
            json!({ "expires-at": "2026-12-17T01:00:00.9+01:00" }),
            json!({ "expires-at": "2026-12-17T00:00:00Z", "valid-for-seconds": null, "max-tokens": null }),
        ),
        (json!({ "max-tokens": 1 }), json!({ "expires-at": null, "valid-for-seconds": null, "max-tokens": 1 })),
    ] {
        let voucher = bench.voucher(&release(limits)).await;
        assert_eq!(bench.entry(&voucher).await["limits"], stated);
    }

    // Without a keypair there is a preview, and no voucher.
    let bob = harness.sign_in("bob").await;
    assert_eq!(harness.post("/api/vouchers/preview", &bob, terms.clone()).await.status, StatusCode::OK);
    assert_eq!(refusal(&harness.post("/api/vouchers", &bob, terms).await), refused(409, "no-keypair", ""));
}

#[tokio::test]
async fn a_voucher_that_does_not_conform_is_refused_with_the_field() {
    let bench = Bench::new().await;
    let good = release(json!({ "max-tokens": 1 }));
    let without_limits = |limits: Value| with(&good, json!({ "limits": limits }));
    let mut missing = good.clone();
    missing.as_object_mut().unwrap().remove("limits");
    for (terms, field) in [
        (missing, "limits"),
        (without_limits(Value::Null), "limits"),
        (without_limits(json!({})), "limits"),
        (without_limits(json!({ "max-tokens": null })), "limits"),
        (without_limits(json!({ "max-tokens": 0 })), "limits.max-tokens"),
        (without_limits(json!({ "max-tokens": 1.5 })), "limits.max-tokens"),
        (without_limits(json!({ "valid-for-seconds": 0 })), "limits.valid-for-seconds"),
        (without_limits(json!({ "expires-at": "2026-12-16T08:00:00Z" })), "limits.expires-at"),
        (without_limits(json!({ "expires-at": "2026-12-16T08:00:00.5Z" })), "limits.expires-at"),
        (without_limits(json!({ "expires-at": "9999-12-31T23:59:59-01:00" })), "limits.expires-at"),
        (without_limits(json!({ "expires-at": "2026-12-17T08:00:00Z", "valid-for-seconds": 60 })), "limits.valid-for-seconds"),
        (without_limits(json!({ "tokens": 1 })), "limits.tokens"),
        (with(&good, json!({ "label": "" })), "label"),
        (with(&good, json!({ "grants": [{ "name": "merge", "value": null, "delegable": true }] })), "grants[0].value"),
        (with(&good, json!({ "grants": [grant("merge", "x", true), grant("merge", "x", false)] })), "grants[1]"),
        (with(&good, json!({ "grants": [grant("operator", "alice", true)] })), "grants[0]"),
        (with(&good, json!({ "directives": [""] })), "directives[0]"),
        (with(&good, json!({ "lifetime-seconds": 0 })), "lifetime-seconds"),
        (with(&good, json!({ "lifetime-seconds": i64::MAX })), "lifetime-seconds"),
        (with(&good, json!({ "expires-at": "2026-12-17T08:00:00Z" })), "expires-at"),
        (with(&good, json!({ "subject": { "kind": "other", "id": "x" } })), "subject"),
    ] {
        for path in ["/api/vouchers", "/api/vouchers/preview"] {
            let answer = bench.harness.post(path, &bench.alice, terms.clone()).await;
            assert_eq!(refusal(&answer), refused(422, "invalid-request", field), "{path} {terms}: {}", answer.text);
        }
    }
    assert_eq!(bench.harness.get("/api/vouchers?state=all", Some(&bench.alice)).await.body, json!({ "vouchers": [] }));
}

// Using one.

#[tokio::test]
async fn a_thread_that_presents_a_voucher_gets_a_token_on_its_terms_and_its_operator_sees_both() {
    let bench = Bench::new().await;
    let harness = &bench.harness;
    let bob = harness.operator_with_keypair("bob").await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 2 }))).await;
    harness.advance(time::Duration::hours(1));

    let pickup = Pickup::new();
    let body = pickup.submission(&presents(&voucher.text, json!({})));
    let answer = harness.submit_body(&body).await;
    let receipt = json!({
        "id": pickup.id(),
        "status": "approved",
        "created-at": "2026-12-16T09:00:00Z",
        "review-url": format!("https://kynes.example.com/requests/{}", pickup.id()),
    });
    assert_eq!((answer.status, &answer.body), (APPROVED, &receipt), "it holds nothing of the voucher or the token");
    let token = bench.collected(&pickup).await;
    assert!(token.valid, "{token:?}");
    assert_eq!((token.operator.as_deref(), token.label.as_deref()), (Some("alice"), Some("Kynes release night")));
    assert_eq!(token.subject.as_ref().unwrap().to_string(), "t3-thread:lead-thread");
    assert_eq!(holds(&token), ["operator=alice*", "merge=wyrd-company/kynes*", "release=wyrd-company/kynes"]);
    assert_eq!(token.directives.iter().map(|directive| directive.text.as_str()).collect::<Vec<_>>(), ["Do not merge until CI is green"]);
    assert_eq!(token.expires.unwrap() - token.issued.unwrap(), time::Duration::hours(8), "counted from the signing");

    // The same again is the same request, and another with its pickup hash is refused.
    let again = harness.submit_body(&body).await;
    assert_eq!((again.status, &again.body), (StatusCode::OK, &receipt));
    let other = harness.submit_body(&with(&body, json!({ "lifetime-seconds": 60 }))).await;
    assert_eq!(refusal(&other), refused(409, "pickup-hash-in-use", ""));
    assert_eq!((bench.standing(&voucher).await, bench.keys.signed()), (standing("live", 1, &["live"]), 1));

    // A voucher names no client and no thread: another client's agent uses it for a third thread.
    let helper = Pickup::new();
    let body = helper.submission(&presents(&voucher.text, json!({ "subject": { "kind": "dagu-run", "id": "nightly/7" } })));
    let answer = harness.agent_call(Method::POST, "/api/agent/requests", Some(&OTHER), Some(body)).await;
    assert_eq!(answer.status, APPROVED, "{}", answer.text);

    // Its operator sees the request, what it came to, and the token, each with the voucher.
    let entry = bench.entry(&voucher).await;
    assert_eq!((&entry["state"], &entry["tokens-used"]), (&json!("used-up"), &json!(2)));
    let subjects: Vec<&Value> = entry["tokens"].as_array().unwrap().iter().map(|token| &token["subject"]).collect();
    assert_eq!(subjects.len(), 2);
    assert!(subjects.contains(&&json!({ "kind": "t3-thread", "id": "lead-thread" })));
    assert!(subjects.contains(&&json!({ "kind": "dagu-run", "id": "nightly/7" })));
    let request = harness.get(&format!("/api/requests/{}", helper.id()), Some(&bench.alice)).await.body;
    let content = with(&release(Value::Null), json!({ "subject": { "kind": "dagu-run", "id": "nightly/7" }, "expires-at": null }));
    let mut content = content;
    content.as_object_mut().unwrap().remove("limits");
    let token = harness.get(&format!("/api/tokens/{}", request["token-id"].as_str().unwrap()), Some(&bench.alice)).await.body;
    assert_eq!(token["voucher-id"], json!(voucher.id));
    let expected = json!({
        "id": helper.id(), "kind": "token", "status": "approved", "client": "other",
        "created-at": "2026-12-16T09:00:00Z", "decided-by": "alice", "decided-at": "2026-12-16T09:00:00Z",
        "token-id": token["id"], "presented-voucher-id": voucher.id, "voucher-id": null, "requested": content, "approved": content,
    });
    assert_eq!(request, expected);
    let list = async |session: &Session, uri: &str, what: &str| {
        harness.get(uri, Some(session)).await.body[what].as_array().unwrap().iter().map(|entry| entry["id"].clone()).collect::<Vec<_>>()
    };
    assert!(list(&bench.alice, "/api/requests", "requests").await.is_empty(), "no one has to decide it");
    assert_eq!(list(&bench.alice, "/api/requests?state=all", "requests").await.len(), 2);
    assert_eq!(list(&bench.alice, "/api/tokens", "tokens").await.len(), 2);

    // Another operator sees and changes none of it.
    for (uri, what) in
        [("/api/requests?state=all", "requests"), ("/api/tokens?state=all", "tokens"), ("/api/vouchers?state=all", "vouchers")]
    {
        assert!(list(&bob, uri, what).await.is_empty(), "{uri}");
    }
    assert_eq!(harness.get(&format!("/api/requests/{}", helper.id()), Some(&bob)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(harness.get(&format!("/api/vouchers/{}", voucher.id), Some(&bob)).await.status, StatusCode::NOT_FOUND);
    let uri = format!("/api/vouchers/{}/cancel", voucher.id);
    let answer = harness.post(&uri, &bob, json!({ "revoke-tokens": true })).await;
    assert_eq!((answer.status, answer.code()), (StatusCode::NOT_FOUND, "not-found"));
    assert_eq!(bench.standing(&voucher).await, standing("used-up", 2, &["live", "live"]));
    // A token that no voucher produced names none.
    let own = harness.post("/api/tokens", &bob, harness::release_night("2026-12-17T08:00:00Z")).await;
    assert_eq!(own.body["voucher-id"], Value::Null);
    bench.assert_kept_out(&voucher);
}

#[tokio::test]
async fn a_request_narrows_a_voucher_and_its_token_holds_no_more_than_was_asked() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "valid-for-seconds": 60 }))).await;
    let endless = bench.voucher(&with(&release(json!({ "valid-for-seconds": 60 })), json!({ "lifetime-seconds": null }))).await;
    let (choice, merge, release) = ("operator=alice", "merge=wyrd-company/kynes", "release=wyrd-company/kynes");
    let row = |name: &str, delegable: bool| grant(name, "wyrd-company/kynes", delegable);
    let passed_on = |held: &str| format!("{held}*");
    let all = vec![passed_on(choice), passed_on(merge), release.to_owned()];
    let end = Some("2026-12-16T16:00:00Z");
    for (voucher, asked, expected, expires) in [
        (&voucher, json!({}), all.clone(), end),
        // Either field alone names all there is to be.
        (&voucher, json!({ "grants": [row("merge", true)] }), vec![passed_on(merge)], end),
        (&voucher, json!({ "operator-choice": { "delegable": true } }), vec![passed_on(choice)], end),
        (&voucher, json!({ "grants": [] }), vec![], end),
        (&voucher, json!({ "operator-choice": null }), vec![], end),
        (&voucher, json!({ "grants": [], "operator-choice": null }), vec![], end),
        (
            &voucher,
            json!({ "operator-choice": { "delegable": false }, "grants": [row("release", false), row("merge", false)] }),
            vec![choice.to_owned(), release.to_owned(), merge.to_owned()],
            end,
        ),
        // The voucher's directives stay, and an empty list adds none.
        (&voucher, json!({ "directives": [] }), all.clone(), end),
        // An end that is no later than the voucher's.
        (&voucher, json!({ "lifetime-seconds": 60 }), all.clone(), Some("2026-12-16T08:01:00Z")),
        (&voucher, json!({ "lifetime-seconds": 28_800 }), all.clone(), end),
        (&voucher, json!({ "expires-at": "2026-12-16T10:00:00.7+01:00" }), all.clone(), Some("2026-12-16T09:00:00Z")),
        (&voucher, json!({ "expires-at": "2026-12-16T16:00:00.9Z" }), all.clone(), end),
        (&voucher, json!({ "expires-at": null, "lifetime-seconds": null }), all.clone(), end),
        (&endless, json!({}), all.clone(), None),
        (&endless, json!({ "lifetime-seconds": 60 }), all.clone(), Some("2026-12-16T08:01:00Z")),
        (&endless, json!({ "expires-at": "2030-01-01T00:00:00Z" }), all.clone(), Some("2030-01-01T00:00:00Z")),
    ] {
        let token = bench.collected(&bench.token(voucher, asked.clone()).await).await;
        assert!(token.valid, "{asked}: {token:?}");
        assert_eq!(holds(&token), expected, "{asked}");
        let parse = |text: &str| time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap();
        assert_eq!(token.expires, expires.map(parse), "{asked}");
        assert_eq!((token.label.as_deref(), token.directives.len()), (Some("Kynes release night"), 1), "{asked}");
    }
}

#[tokio::test]
async fn a_request_beyond_a_voucher_is_refused_and_neither_stored_nor_counted() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let bare = bench.voucher(&json!({ "label": "No grants", "lifetime-seconds": 60, "limits": { "max-tokens": 1 } })).await;
    let kynes = "wyrd-company/kynes";
    let row = |name: &str, value: &str, delegable: bool| json!({ "grants": [grant("merge", kynes, true), grant(name, value, delegable)] });
    let mut many = row("merge", kynes, false);
    many["grants"] = json!(vec![grant("merge", kynes, true); 101]);
    for (voucher, asked, field) in [
        // Grants the voucher does not hold, or not so.
        (&voucher, row("deploy", kynes, false), "grants[1]"),
        (&voucher, row("release", "wyrd-company/xolotl", false), "grants[1]"),
        (&voucher, row("release", "wyrd-company/kynes ", false), "grants[1]"),
        (&voucher, row("release", "Wyrd-Company/Kynes", false), "grants[1]"),
        (&voucher, row("release", "", false), "grants[1]"),
        (&voucher, row("Release", kynes, false), "grants[1]"),
        (&voucher, row("operator", "alice", false), "grants[1]"),
        (&voucher, row("release", kynes, true), "grants[1].delegable"),
        (&voucher, row("merge", kynes, true), "grants[1]"),
        (&voucher, row("merge", kynes, false), "grants[1]"),
        (&voucher, many, "grants"),
        (&bare, json!({ "operator-choice": { "delegable": false } }), "operator-choice"),
        (&bare, json!({ "grants": [grant("merge", kynes, false)] }), "grants[0]"),
        // A null is no list, and is not read as one that is absent, which asks for everything.
        (&voucher, json!({ "grants": null }), "grants"),
        (&voucher, json!({ "grants": [{ "name": "merge", "value": null, "delegable": false }] }), "grants[0].value"),
        (&voucher, json!({ "grants": [{ "name": "merge", "value": kynes }] }), "grants[0].delegable"),
        // A later end, two ends, and none that is one.
        (&voucher, json!({ "lifetime-seconds": 28_801 }), "lifetime-seconds"),
        (&voucher, json!({ "lifetime-seconds": 0 }), "lifetime-seconds"),
        (&voucher, json!({ "lifetime-seconds": -60 }), "lifetime-seconds"),
        (&voucher, json!({ "expires-at": "2026-12-16T16:00:01Z" }), "expires-at"),
        (&voucher, json!({ "expires-at": "2026-12-16T15:00:01-02:00" }), "expires-at"),
        (&voucher, json!({ "expires-at": "9999-12-31T23:59:59-01:00" }), "expires-at"),
        (&voucher, json!({ "expires-at": "2026-12-16T07:59:59Z" }), "expires-at"),
        (&voucher, json!({ "expires-at": "2026-12-16T09:00:00+01:00" }), "expires-at"),
        (&voucher, json!({ "expires-at": "2026-12-16T09:00:00Z", "lifetime-seconds": 60 }), "lifetime-seconds"),
        // What the voucher states, whatever it says, and what belongs to no request for a token.
        (&voucher, json!({ "label": "Kynes release night" }), "label"),
        (&voucher, json!({ "label": null }), "label"),
        (&voucher, json!({ "directives": ["Do not merge until CI is green"] }), "directives"),
        (&voucher, json!({ "directives": null }), "directives"),
        (&voucher, json!({ "template": "release" }), "template"),
        (&voucher, json!({ "limits": { "max-tokens": 5 } }), "limits"),
        (&voucher, json!({ "voucher-hash": "0".repeat(64) }), "voucher-hash"),
        (&voucher, json!({ "requested-by": { "kind": "other", "id": "x" } }), "requested-by"),
        (&voucher, json!({ "subject": { "kind": "person", "id": "x" } }), "subject.kind"),
        (&voucher, json!({ "subject": { "kind": "other", "id": "" } }), "subject.id"),
        (&voucher, json!({ "pickup-hash": "short" }), "pickup-hash"),
        (&voucher, json!({ "voucher": 5 }), "voucher"),
        (&voucher, json!({ "voucher": null }), "voucher"),
        // A voucher approves a request for a token, and none for anything else.
        (&voucher, json!({ "kind": "voucher" }), "voucher"),
        (&voucher, json!({ "kind": "template" }), "voucher"),
    ] {
        let body = with(&Pickup::new().submission(&presents(&voucher.text, json!({}))), asked.clone());
        let answer = bench.harness.submit_body(&body).await;
        assert_eq!(refusal(&answer), refused(422, "invalid-request", field), "{asked}: {}", answer.text);
        assert!(!answer.text.contains(secret(voucher)), "{asked}: {}", answer.text);
    }
    // One that is too large is refused before anything in it is looked at.
    let body = Pickup::new().submission(&presents(&voucher.text, json!({ "subject": { "kind": "other", "id": "x".repeat(65 * 1024) } })));
    assert_eq!(refusal(&bench.harness.submit_body(&body).await), refused(400, "bad-request", ""));

    assert_eq!((bench.requests(), bench.keys.signed()), (vec![], 0));
    for voucher in [&voucher, &bare] {
        assert_eq!(bench.standing(voucher).await, standing("live", 0, &[]));
        // The one use is still there.
        bench.token(voucher, json!({})).await;
    }
}

// Its limits.

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_yield_exactly_as_many_tokens_as_the_voucher_may() {
    const MOST: usize = 7;
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": MOST, "valid-for-seconds": 60 }))).await;
    let start = tokio::sync::Barrier::new(40);
    let mut presenting = tokio::task::JoinSet::new();
    let bodies: Vec<(Pickup, Value)> = (0..40)
        .map(|_| Pickup::new())
        .map(|pickup| {
            let body = pickup.submission(&presents(&voucher.text, json!({})));
            (pickup, body)
        })
        .collect();
    let start = Arc::new(start);
    for (_, body) in &bodies {
        let (router, start, body) = (bench.harness.router.clone(), start.clone(), body.to_string());
        let proof = bench.harness.proof(&WORKSPACE.identity(), &Method::POST, "/api/agent/requests", body.as_bytes());
        presenting.spawn(async move {
            use http_body_util::BodyExt;
            use tower::ServiceExt;
            let request = axum::http::Request::post("/api/agent/requests");
            let request = proof
                .into_iter()
                .fold(request, |request, (name, value)| request.header(name, value))
                .header("Content-Type", "application/json")
                .body(axum::body::Body::from(body))
                .unwrap();
            start.wait().await;
            let response = router.oneshot(request).await.unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<Value>(&body).unwrap())
        });
    }
    let answers = presenting.join_all().await;
    let approved = answers.iter().filter(|(status, body)| *status == APPROVED && body["status"] == "approved").count();
    let used_up = answers.iter().filter(|(status, body)| *status == StatusCode::FORBIDDEN && body["code"] == "voucher-used-up").count();
    assert_eq!((approved, used_up), (MOST, 40 - MOST), "{answers:?}");
    assert_eq!((bench.keys.signed(), bench.requests()), (MOST, vec!["approved".to_owned(); MOST]), "the refused ones are not stored");
    assert_eq!(bench.standing(&voucher).await, standing("used-up", 7, &["live"; MOST]));
    let mut tokens = 0;
    for (pickup, _) in &bodies {
        let collected = bench.harness.collect(pickup, 0).await;
        tokens += usize::from(collected.body["token"].is_string());
    }
    assert_eq!(tokens, MOST);
}

#[tokio::test]
async fn a_voucher_that_ended_is_refused_for_the_first_reason_that_applies() {
    let bench = Bench::new().await;
    let harness = &bench.harness;
    let present = async |voucher: &Voucher| refusal(&bench.present(voucher, json!({})).await.1);
    let ended = |code: &str| refused(403, code, "");
    let fine = refused(201, "", "");

    // A time and a number each hold on their own, and together.
    let hour = json!({ "valid-for-seconds": 3600 });
    let (by_time, by_number) = (bench.voucher(&release(hour.clone())).await, bench.voucher(&release(json!({ "max-tokens": 1 }))).await);
    let both = bench.voucher(&release(with(&hour, json!({ "max-tokens": 1 })))).await;
    let both_unused = bench.voucher(&release(with(&hour, json!({ "max-tokens": 1 })))).await;
    let (cancelled, cancelled_and_used) =
        (bench.voucher(&release(hour.clone())).await, bench.voucher(&release(with(&hour, json!({ "max-tokens": 1 })))).await);
    assert_eq!(present(&by_number).await, fine);
    assert_eq!(present(&both).await, fine);
    assert_eq!(present(&cancelled_and_used).await, fine);
    for voucher in [&cancelled, &cancelled_and_used] {
        assert_eq!(bench.cancel(voucher, None).await.status, StatusCode::OK);
    }
    let first = bench.token(&by_time, json!({})).await;
    // It can be used up to and at the second it ends.
    harness.advance(time::Duration::hours(1));
    assert_eq!(present(&by_time).await, fine);
    assert_eq!(bench.standing(&by_time).await.0, "live");
    harness.advance(time::Duration::seconds(1));
    let states = [
        (&by_time, "expired"),
        (&by_number, "used-up"),
        (&both, "used-up"),
        (&both_unused, "expired"),
        (&cancelled, "cancelled"),
        (&cancelled_and_used, "cancelled"),
    ];
    let before = bench.requests();
    for (voucher, state) in states {
        assert_eq!(bench.standing(voucher).await.0, state);
        assert_eq!(present(voucher).await, ended(&format!("voucher-{state}")));
        // That comes before what is wrong with what was asked for.
        let beyond = bench.present(voucher, json!({ "grants": [grant("deploy", "x", true)] })).await.1;
        assert_eq!(refusal(&beyond), ended(&format!("voucher-{state}")));
    }
    let listed = |all: Value| all["vouchers"].as_array().unwrap().len();
    assert_eq!(listed(harness.get("/api/vouchers", Some(&bench.alice)).await.body), 0);
    assert_eq!(listed(harness.get("/api/vouchers?state=all", Some(&bench.alice)).await.body), 6);

    // A text that no voucher has, in a voucher's form or in any other.
    let unknown = |text: &str| Voucher { id: String::new(), text: text.to_owned() };
    let shortened = &by_number.text[..by_number.text.len() - 1];
    for text in [&format!("kynes-voucher.{}", "A".repeat(43)), shortened, &format!("{} ", by_number.text), &by_number.id, ""] {
        let answer = harness.submit_body(&Pickup::new().submission(&presents(&unknown(text).text, json!({})))).await;
        assert_eq!(refusal(&answer), ended("voucher-unknown"), "{text:?}");
    }
    assert_eq!(bench.requests(), before, "a refused request is not stored");

    // What was approved before it ended is still answered and collected.
    let again = harness.submit_body(&first.submission(&presents(&by_time.text, json!({})))).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")));
    assert!(bench.collected(&first).await.valid, "the token lasts for its own lifetime");
}

#[tokio::test]
async fn a_use_that_was_reserved_in_time_yields_a_token_with_its_whole_lifetime() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "valid-for-seconds": 60, "max-tokens": 1 }))).await;
    bench.keys.then([Meets::Wait { signed: false }]);
    let ((pickup, answer), ()) = tokio::join!(bench.present(&voucher, json!({})), async {
        bench.keys.waiting().await;
        bench.harness.advance(time::Duration::hours(2));
        bench.keys.go.notify_one();
    });
    assert_eq!(answer.status, APPROVED, "{}", answer.text);
    let token = bench.collected(&pickup).await;
    assert_eq!(token.issued.unwrap(), bench.harness.now());
    assert_eq!(token.expires.unwrap() - token.issued.unwrap(), time::Duration::hours(8));
}

/// The fixed expiry is as late as the voucher allows when its use is reserved. The clock is set back, or goes on, before the token is signed.
#[tokio::test]
async fn a_token_never_outlasts_the_voucher_s_lifetime_whatever_the_clock_does_before_it_is_signed() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&with(&release(json!({ "max-tokens": 100 })), json!({ "lifetime-seconds": 60 }))).await;
    for (asked, moves, lasts) in [
        // An expiry in so many seconds: the earlier of it and a minute from the signing.
        (json!({ "expires-in": 60 }), -2, 60),
        (json!({ "expires-in": 60 }), -3600, 60),
        (json!({ "expires-in": 60 }), 0, 60),
        (json!({ "expires-in": 60 }), 20, 40),
        (json!({ "expires-in": 30 }), -2, 32),
        (json!({ "expires-in": 30 }), -40, 60),
        // A lifetime, and none that is asked for, count from the signing.
        (json!({ "lifetime-seconds": 30 }), -40, 30),
        (json!({}), -40, 60),
        (json!({}), 20, 60),
    ] {
        let start = bench.harness.now();
        let ends = |seconds: &Value| json!({ "expires-at": rfc3339(start + time::Duration::seconds(seconds.as_i64().unwrap())) });
        let body = asked.get("expires-in").map_or(asked.clone(), ends);
        bench.keys.then([Meets::Wait { signed: false }]);
        let ((pickup, answer), ()) = tokio::join!(bench.present(&voucher, body), async {
            bench.keys.waiting().await;
            bench.harness.advance(time::Duration::seconds(moves));
            bench.keys.go.notify_one();
        });
        assert_eq!(answer.status, APPROVED, "{asked} {moves}: {}", answer.text);
        let token = bench.collected(&pickup).await;
        let (issued, expires) = (token.issued.unwrap(), token.expires.unwrap());
        assert_eq!((issued, (expires - issued).whole_seconds()), (bench.harness.now(), lasts), "{asked} {moves}");
        // Its operator sees when it really ends.
        let entry = bench.entry(&voucher).await["tokens"].as_array().unwrap().iter().map(|token| token["id"].clone()).collect::<Vec<_>>();
        let mut stated = Vec::new();
        for id in entry {
            stated.push(
                bench.harness.get(&format!("/api/tokens/{}", id.as_str().unwrap()), Some(&bench.alice)).await.body["expires-at"].clone(),
            );
        }
        assert!(stated.contains(&json!(rfc3339(expires))), "{asked} {moves}: {stated:?}");
        // So that no two tokens end at the same time.
        bench.harness.advance(time::Duration::minutes(7));
    }
}

/// The request arrives in time and has to wait for its turn, so the moment that counts is the one at which its use is reserved.
#[tokio::test]
async fn a_voucher_is_judged_at_the_moment_the_use_is_reserved() {
    let bench = Bench::new().await;
    for (waits, code) in [(60, None), (61, Some("voucher-expired"))] {
        let voucher = bench.voucher(&release(json!({ "valid-for-seconds": 60, "max-tokens": 1 }))).await;
        let before = (bench.requests(), bench.keys.signed());
        let (((pickup, answer), ()), arrived) = {
            let arrived = bench.harness.now();
            // The connection that holds the database is there first.
            let busy = bench.while_the_database_is_busy(|| bench.harness.advance(time::Duration::seconds(waits)));
            let present = async {
                tokio::task::yield_now().await;
                bench.present(&voucher, json!({})).await
            };
            (tokio::join!(present, busy), arrived)
        };
        match code {
            Some(code) => {
                assert_eq!(refusal(&answer), refused(403, code, ""), "{}", answer.text);
                assert_eq!((bench.requests(), bench.keys.signed()), before, "nothing is stored or signed");
                assert_eq!(bench.standing(&voucher).await, standing("expired", 0, &[]));
            }
            None => {
                assert_eq!(answer.status, APPROVED, "{}", answer.text);
                let token = bench.collected(&pickup).await;
                assert_eq!(
                    token.expires.unwrap() - token.issued.unwrap(),
                    time::Duration::hours(8),
                    "a use in time has its whole lifetime"
                );
                let request = bench.harness.get(&format!("/api/requests/{}", pickup.id()), Some(&bench.alice)).await.body;
                assert_eq!(request["decided-at"], json!(rfc3339(arrived + time::Duration::seconds(waits))));
            }
        }
    }
}

#[tokio::test]
async fn a_voucher_is_created_and_cancelled_at_the_moment_that_is_stored() {
    let bench = Bench::new().await;
    let harness = &bench.harness;
    let minute = || harness.advance(time::Duration::minutes(1));
    let start = harness.now();
    let after = |minutes: i64| json!(rfc3339(start + time::Duration::minutes(minutes)));
    // Its time counts from when it is created, and a time that has passed by then is none.
    let create = async |limits: Value| {
        let create = async {
            tokio::task::yield_now().await;
            harness.post("/api/vouchers", &bench.alice, release(limits)).await
        };
        tokio::join!(create, bench.while_the_database_is_busy(minute)).0
    };
    let created = create(json!({ "valid-for-seconds": 600 })).await;
    assert_eq!(created.body["voucher"]["created-at"], after(1), "{}", created.text);
    assert_eq!(created.body["voucher"]["limits"]["expires-at"], after(11));
    let late = create(json!({ "expires-at": after(2) })).await;
    assert_eq!(refusal(&late), refused(422, "invalid-request", "limits.expires-at"), "{}", late.text);

    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let voucher = Voucher { id: text(&created.body["voucher"]["id"]), text: text(&created.body["text"]) };
    bench.token(&voucher, json!({})).await;
    let cancel = async {
        tokio::task::yield_now().await;
        bench.cancel(&voucher, Some(json!({ "revoke-tokens": true }))).await
    };
    let (cancelled, ()) = tokio::join!(cancel, bench.while_the_database_is_busy(minute));
    assert_eq!(cancelled.body["cancelled-at"], after(3), "{}", cancelled.text);
    let token = harness.get(&format!("/api/tokens/{}", text(&cancelled.body["tokens"][0]["id"])), Some(&bench.alice)).await.body;
    assert_eq!((&token["issued-at"], &token["revoked-at"]), (&after(2), &after(3)));
}

#[tokio::test]
async fn a_token_that_was_revoked_or_has_expired_is_still_a_use() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 2 }))).await;
    bench.token(&voucher, json!({})).await;
    let revoked = bench.entry(&voucher).await["tokens"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(bench.harness.post(&format!("/api/tokens/{revoked}/revoke"), &bench.alice, json!({})).await.status, StatusCode::OK);
    bench.harness.advance(time::Duration::seconds(1));
    bench.token(&voucher, json!({ "lifetime-seconds": 1 })).await;
    bench.harness.advance(time::Duration::minutes(1));
    assert_eq!(bench.standing(&voucher).await, standing("used-up", 2, &["revoked", "expired"]));
    assert_eq!(bench.present(&voucher, json!({})).await.1.code(), "voucher-used-up");
}

// When signing or storing fails.

#[tokio::test]
async fn a_token_that_could_not_be_signed_uses_nothing_and_the_same_submission_is_taken_again() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let pickup = Pickup::new();
    let body = pickup.submission(&presents(&voucher.text, json!({ "expires-at": "2026-12-16T09:00:00Z" })));
    // The operator's missing key is nothing the agent can act on, so it is as any other failure of the key store.
    for meets in [Meets::Outage { waits: false }, Meets::NoKey] {
        bench.keys.then([meets]);
        let failed = bench.harness.submit_body(&body).await;
        assert_eq!(refusal(&failed), refused(503, "custody-unavailable", ""), "{}", failed.text);
        assert_eq!((bench.requests(), bench.standing(&voucher).await), (vec![], standing("live", 0, &[])));
        assert_eq!(bench.harness.collect(&pickup, 0).await.status, StatusCode::NOT_FOUND);
    }
    // The end that was asked for passes while the key is fetched.
    bench.keys.then([Meets::Wait { signed: false }]);
    let (late, ()) = tokio::join!(bench.harness.submit_body(&body), async {
        bench.keys.waiting().await;
        assert_eq!(bench.standing(&voucher).await, standing("used-up", 1, &[]), "it is reserved before the key is used");
        assert_eq!(bench.present(&voucher, json!({})).await.1.code(), "voucher-used-up");
        *bench.harness.clock.lock().unwrap() += time::Duration::hours(1);
        bench.keys.go.notify_one();
    });
    assert_eq!(refusal(&late), refused(422, "invalid-request", "expires-at"), "{}", late.text);
    assert_eq!((bench.requests(), bench.standing(&voucher).await), (vec![], standing("live", 0, &[])));
    assert_eq!(bench.keys.signed(), 0);

    let body = pickup.submission(&presents(&voucher.text, json!({})));
    let answer = bench.harness.submit_body(&body).await;
    assert_eq!((answer.status, &answer.body["status"]), (APPROVED, &json!("approved")), "{}", answer.text);
    assert_eq!((bench.keys.signed(), bench.standing(&voucher).await), (1, standing("used-up", 1, &["live"])));
}

#[tokio::test]
async fn a_request_that_cannot_be_stored_uses_nothing() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let body = Pickup::new().submission(&presents(&voucher.text, json!({})));
    let refuse = "CREATE TRIGGER fail_request BEFORE INSERT ON requests BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    bench.database().execute_batch(refuse).unwrap();
    assert_eq!(refusal(&bench.harness.submit_body(&body).await), refused(503, "storage-unavailable", ""));
    assert_eq!((bench.keys.signed(), bench.standing(&voucher).await), (0, standing("live", 0, &[])));
    bench.database().execute_batch("DROP TRIGGER fail_request;").unwrap();
    assert_eq!(bench.harness.submit_body(&body).await.status, APPROVED);
}

#[tokio::test]
async fn the_same_submission_sent_while_the_first_is_signed_gets_the_same_answer_with_one_use() {
    let bench = Bench::new().await;
    for signed in [false, true] {
        let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
        let pickup = Pickup::new();
        let body = pickup.submission(&presents(&voucher.text, json!({})));
        bench.keys.then([Meets::Wait { signed }]);
        let before = bench.keys.signed();
        let meanwhile = async {
            bench.keys.waiting().await;
            // Long enough for the second to have been answered, if it did not wait.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            assert_eq!(bench.requests().last().unwrap(), "issuing");
            assert_eq!(bench.harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
            // Its operator has nothing to do about it, and cannot decide it.
            assert_eq!(bench.harness.get("/api/requests", Some(&bench.alice)).await.body, json!({ "requests": [] }));
            let terms = harness::release_night("2026-12-17T08:00:00Z");
            assert_eq!(bench.harness.approve(&pickup, &bench.alice, &terms).await.code(), "request-already-decided");
            assert_eq!(bench.harness.deny(&pickup, &bench.alice).await.code(), "request-already-decided");
            bench.keys.go.notify_one();
        };
        let second = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            bench.harness.submit_body(&body).await
        };
        let (first, second, ()) = tokio::join!(bench.harness.submit_body(&body), second, meanwhile);
        assert_eq!((first.status, second.status), (APPROVED, StatusCode::OK), "{} {}", first.text, second.text);
        assert_eq!((&first.body, &first.body["status"]), (&second.body, &json!("approved")));
        assert_eq!((bench.keys.signed() - before, bench.standing(&voucher).await), (1, standing("used-up", 1, &["live"])));
    }
}

/// Each copy may find that the request is not stored yet, and then that the voucher is used up, by another copy of itself. It is not refused for that, because the client would give up a token that it has.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_submission_that_arrives_several_times_at_once_is_never_refused_for_the_use_it_made_itself() {
    let bench = Arc::new(Bench::new().await);
    for _ in 0..60 {
        let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
        let body = Arc::new(Pickup::new().submission(&presents(&voucher.text, json!({}))));
        let mut copies = tokio::task::JoinSet::new();
        for _ in 0..6 {
            let (bench, body) = (bench.clone(), body.clone());
            copies.spawn(async move { bench.harness.submit_body(&body).await });
        }
        let answers = copies.join_all().await;
        assert_eq!(answers.iter().filter(|answer| answer.status == APPROVED).count(), 1);
        for answer in &answers {
            assert_eq!((&answer.body["status"], &answer.body), (&json!("approved"), &answers[0].body), "{}", answer.text);
        }
        assert_eq!(bench.standing(&voucher).await, standing("used-up", 1, &["live"]));
    }
    assert_eq!(bench.keys.signed(), 60);
}

/// The request that the second submission waits for is gone when the attempt fails. That is a failure to sign for both, and says to send it again.
#[tokio::test]
async fn a_submission_that_waits_for_an_attempt_that_fails_is_told_to_send_it_again() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let body = Pickup::new().submission(&presents(&voucher.text, json!({})));
    bench.keys.then([Meets::Outage { waits: true }]);
    let second = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        bench.harness.submit_body(&body).await
    };
    let let_go = async {
        bench.keys.waiting().await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        bench.keys.go.notify_one();
    };
    let (first, second, ()) = tokio::join!(bench.harness.submit_body(&body), second, let_go);
    for answer in [first, second] {
        assert_eq!(refusal(&answer), refused(503, "custody-unavailable", ""), "{}", answer.text);
    }
    assert_eq!((bench.requests(), bench.standing(&voucher).await), (vec![], standing("live", 0, &[])));
    assert_eq!(bench.harness.submit_body(&body).await.status, APPROVED);
}

#[tokio::test]
async fn a_connection_that_drops_while_the_token_is_signed_loses_neither_the_token_nor_a_use() {
    let bench = Bench::new().await;
    for signed in [false, true] {
        let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
        let pickup = Pickup::new();
        let body = pickup.submission(&presents(&voucher.text, json!({})));
        bench.keys.then([Meets::Wait { signed }]);
        tokio::select! {
            answer = bench.harness.submit_body(&body) => panic!("{}", answer.text),
            () = bench.keys.waiting() => {}
        }
        bench.keys.go.notify_one();
        let again = bench.harness.submit_body(&body).await;
        assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")), "{}", again.text);
        assert!(bench.collected(&pickup).await.valid);
        assert_eq!(bench.standing(&voucher).await, standing("used-up", 1, &["live"]));
    }
    assert_eq!(bench.keys.signed(), 2);
}

#[tokio::test]
async fn a_token_that_could_not_be_stored_is_stored_by_the_same_submission_or_by_the_operator_and_signed_once() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 2, "valid-for-seconds": 60 }))).await;
    let (by_agent, by_operator) = (Pickup::new(), Pickup::new());
    let body = |pickup: &Pickup| pickup.submission(&presents(&voucher.text, json!({ "lifetime-seconds": 3600 })));
    bench.harness.fail_storing(true);
    for pickup in [&by_agent, &by_operator] {
        // Sent again while storing still fails, it signs nothing.
        for _ in 0..2 {
            let failed = bench.harness.submit_body(&body(pickup)).await;
            assert_eq!(refusal(&failed), refused(503, "token-not-stored", ""), "{}", failed.text);
        }
        assert_eq!(bench.harness.collect(pickup, 0).await.body, json!({ "status": "pending" }));
    }
    assert_eq!((bench.keys.signed(), bench.standing(&voucher).await), (2, standing("used-up", 2, &[])), "each holds its use");
    let bob = bench.harness.operator_with_keypair("bob").await;
    let uri = format!("/api/requests/{}", by_operator.id());
    let entry = bench.harness.get(&uri, Some(&bench.alice)).await.body;
    assert_eq!((&entry["status"], &entry["presented-voucher-id"]), (&json!("issuing"), &json!(voucher.id)), "{entry}");
    assert_eq!(bench.harness.get(&uri, Some(&bob)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(bench.harness.approve(&by_operator, &bob, &entry["approved"]).await.code(), "request-already-decided");
    let wider = with(&entry["approved"], json!({ "lifetime-seconds": 7200 }));
    assert_eq!(bench.harness.approve(&by_operator, &bench.alice, &wider).await.code(), "request-already-decided");

    bench.harness.fail_storing(false);
    // The voucher's time is over by now, which changes nothing for what it approved before.
    bench.harness.advance(time::Duration::minutes(5));
    let again = bench.harness.submit_body(&body(&by_agent)).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")), "{}", again.text);
    let finished = bench.harness.approve(&by_operator, &bench.alice, &entry["approved"]).await;
    assert_eq!((finished.status, &finished.body["token"]["voucher-id"]), (StatusCode::CREATED, &json!(voucher.id)), "{}", finished.text);
    let again = bench.harness.submit_body(&body(&by_operator)).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")), "{}", again.text);
    for pickup in [&by_agent, &by_operator] {
        let token = bench.collected(pickup).await;
        assert_eq!(token.expires.unwrap() - token.issued.unwrap(), time::Duration::hours(1));
    }
    assert_eq!((bench.keys.signed(), bench.standing(&voucher).await), (2, standing("used-up", 2, &["live", "live"])));
}

/// The signature failed and so does deleting the request. It counts as used, because it stays, and nothing signs it again.
#[tokio::test]
async fn a_claim_that_cannot_be_undone_wastes_its_use_and_yields_no_token() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let pickup = Pickup::new();
    let body = pickup.submission(&presents(&voucher.text, json!({})));
    let refuse = "CREATE TRIGGER fail_undo BEFORE DELETE ON requests BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    bench.database().execute_batch(refuse).unwrap();
    bench.keys.then([Meets::Outage { waits: false }]);
    assert_eq!(refusal(&bench.harness.submit_body(&body).await), refused(503, "custody-unavailable", ""));
    let again = tokio::time::timeout(std::time::Duration::from_secs(5), bench.harness.submit_body(&body));
    assert_eq!(refusal(&again.await.expect("it does not wait")), refused(503, "storage-unavailable", ""));
    bench.database().execute_batch("DROP TRIGGER fail_undo;").unwrap();
    assert_eq!(bench.standing(&voucher).await, standing("used-up", 1, &[]));

    let Bench { harness, keys, .. } = bench;
    let bench = Bench::open(harness.stop(), keys).await;
    let again = bench.harness.submit_body(&body).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("interrupted")), "{}", again.text);
    assert_eq!(bench.harness.collect(&pickup, 0).await.body, json!({ "status": "interrupted" }));
    assert_eq!((bench.keys.signed(), bench.standing(&voucher).await), (0, standing("used-up", 1, &[])));
}

// Cancelling one.

/// What `cancel` takes, and whether it says to revoke the tokens.
fn cancellations() -> [(Option<Value>, bool); 4] {
    [
        (None, false),
        (Some(json!({})), false),
        (Some(json!({ "revoke-tokens": false })), false),
        (Some(json!({ "revoke-tokens": true })), true),
    ]
}

#[tokio::test]
async fn cancelling_a_voucher_stops_it_and_revokes_its_tokens_only_when_that_is_asked_for() {
    let bench = Bench::new().await;
    let harness = &bench.harness;
    let bystander = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let others = bench.token(&bystander, json!({})).await;
    for (body, revokes) in cancellations() {
        let voucher = bench.voucher(&release(json!({ "max-tokens": 3 }))).await;
        let (first, second) = (bench.token(&voucher, json!({})).await, bench.token(&voucher, json!({ "grants": [] })).await);
        let text = harness.collect(&first, 0).await.body["token"].as_str().unwrap().to_owned();
        let at = harness.now();
        let cancelled = bench.cancel(&voucher, body.clone()).await;
        assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.text);
        assert_eq!(cancelled.body, bench.entry(&voucher).await);
        let state = if revokes { "revoked" } else { "live" };
        assert_eq!(bench.standing(&voucher).await, standing("cancelled", 2, &[state, state]), "{body:?}");
        assert_eq!(bench.verify(&text).await.valid, !revokes, "{body:?}");
        assert_eq!(harness.collect(&second, 0).await.body["status"], if revokes { "revoked" } else { "approved" });
        assert_eq!(bench.present(&voucher, json!({})).await.1.code(), "voucher-cancelled");

        // Again, and later with revoking: the first time stays.
        harness.advance(time::Duration::minutes(1));
        let again = bench.cancel(&voucher, Some(json!({ "revoke-tokens": true }))).await;
        assert_eq!((again.status, &again.body["cancelled-at"]), (StatusCode::OK, &cancelled.body["cancelled-at"]), "{}", again.text);
        assert_eq!(bench.standing(&voucher).await, standing("cancelled", 2, &["revoked", "revoked"]));
        let revoked_at = async |token: &Value| {
            harness.get(&format!("/api/tokens/{}", token["id"].as_str().unwrap()), Some(&bench.alice)).await.body["revoked-at"].clone()
        };
        let when = rfc3339(if revokes { at } else { harness.now() });
        assert_eq!(revoked_at(&again.body["tokens"][0]).await, json!(when), "a token is revoked once");
        assert!(!bench.verify(&text).await.valid);
        bench.cancel(&voucher, None).await;
        assert_eq!(bench.standing(&voucher).await.2, ["revoked", "revoked"], "cancelling takes no revocation back");
    }
    assert!(bench.collected(&others).await.valid, "no other voucher's token is revoked");
    assert_eq!(bench.standing(&bystander).await, standing("used-up", 1, &["live"]));

    // What is not a cancellation changes nothing.
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    for (body, field) in [
        (json!({ "revoke-tokens": null }), "revoke-tokens"),
        (json!({ "revoke": true }), "revoke"),
        (json!([]), ""),
        (json!([true]), ""),
        (json!(true), ""),
        (Value::Null, ""),
    ] {
        assert_eq!(refusal(&bench.cancel(&voucher, Some(body)).await), refused(422, "invalid-request", field));
    }
    let unknown = Voucher { id: "0".repeat(32), text: String::new() };
    assert_eq!(bench.cancel(&unknown, None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(bench.standing(&voucher).await.0, "live");
}

#[tokio::test]
async fn a_token_that_is_being_signed_when_its_voucher_is_cancelled_is_discarded_and_its_request_denied() {
    let bench = Bench::new().await;
    for (body, _) in cancellations() {
        for signed in [false, true] {
            let voucher = bench.voucher(&release(json!({ "max-tokens": 2 }))).await;
            bench.token(&voucher, json!({})).await;
            let pickup = Pickup::new();
            let submission = pickup.submission(&presents(&voucher.text, json!({})));
            bench.keys.then([Meets::Wait { signed }]);
            let reserved = Notify::new();
            let pickup_found = Notify::new();
            let (answer, waited, ()) = tokio::join!(
                bench.harness.submit_body(&submission),
                async {
                    // Look up the pickup only once the voucher use is reserved.
                    reserved.notified().await;
                    let pending = bench.harness.collect(&pickup, 0).await;
                    assert_eq!(pending.body, json!({ "status": "pending" }));
                    pickup_found.notify_one();
                    bench.harness.collect(&pickup, 10).await
                },
                async {
                    bench.keys.waiting().await;
                    reserved.notify_one();
                    pickup_found.notified().await;
                    let cancelled = bench.cancel(&voucher, body.clone()).await;
                    assert_eq!((&cancelled.body["state"], &cancelled.body["tokens-used"]), (&json!("cancelled"), &json!(2)));
                    bench.harness.advance(time::Duration::minutes(1));
                    bench.keys.go.notify_one();
                }
            );
            assert_eq!((answer.status, &answer.body["status"]), (APPROVED, &json!("denied")), "{}", answer.text);
            assert_eq!(waited.body, json!({ "status": "denied" }));
            let again = bench.harness.submit_body(&submission).await;
            assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("denied")), "{}", again.text);
            let (_, used, tokens) = bench.standing(&voucher).await;
            assert_eq!((used, tokens.len()), (1, 1), "{body:?} {signed}: the one before it alone");
            // Its operator sees that it was denied, when the voucher was cancelled, and that nothing was approved.
            let request = bench.harness.get(&format!("/api/requests/{}", pickup.id()), Some(&bench.alice)).await.body;
            let cancelled = bench.entry(&voucher).await["cancelled-at"].clone();
            assert_eq!((&request["decided-by"], &request["decided-at"]), (&json!("alice"), &cancelled), "{request}");
            assert_eq!((&request["token-id"], &request["approved"]), (&Value::Null, &Value::Null), "{request}");
        }
    }
}

/// Nothing was signed, so there is nothing to deny: the claim is undone as after any failure, and the voucher is cancelled for whoever comes next.
#[tokio::test]
async fn a_voucher_cancelled_while_signing_fails_is_cancelled_for_the_submission_sent_again() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
    let body = Pickup::new().submission(&presents(&voucher.text, json!({})));
    bench.keys.then([Meets::Outage { waits: true }]);
    let (answer, ()) = tokio::join!(bench.harness.submit_body(&body), async {
        bench.keys.waiting().await;
        let cancelled = bench.cancel(&voucher, None).await;
        assert_eq!(cancelled.body["tokens-used"], 1, "it is still being signed");
        bench.keys.go.notify_one();
    });
    assert_eq!(refusal(&answer), refused(503, "custody-unavailable", ""), "{}", answer.text);
    assert_eq!((bench.requests(), bench.standing(&voucher).await), (vec![], standing("cancelled", 0, &[])));
    assert_eq!(refusal(&bench.harness.submit_body(&body).await), refused(403, "voucher-cancelled", ""));
    assert_eq!(bench.keys.signed(), 0);
}

#[tokio::test]
async fn a_signed_token_that_is_held_is_discarded_when_its_voucher_is_cancelled() {
    let bench = Bench::new().await;
    for (body, _) in cancellations() {
        let voucher = bench.voucher(&release(json!({ "max-tokens": 3 }))).await;
        let other = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
        let (held, kept) = (Pickup::new(), Pickup::new());
        let submissions =
            [(&held, &voucher), (&kept, &other)].map(|(pickup, voucher)| pickup.submission(&presents(&voucher.text, json!({}))));
        bench.harness.fail_storing(true);
        for submission in &submissions {
            assert_eq!(bench.harness.submit_body(submission).await.code(), "token-not-stored");
        }
        bench.harness.fail_storing(false);
        let cancelled = bench.cancel(&voucher, body).await;
        // The answer already leaves out the use that it took back.
        assert_eq!((cancelled.status, &cancelled.body["tokens-used"]), (StatusCode::OK, &json!(0)), "{}", cancelled.text);
        assert_eq!(cancelled.body, bench.entry(&voucher).await);
        // Without anyone sending it again.
        assert_eq!(bench.harness.collect(&held, 0).await.body, json!({ "status": "denied" }));
        let again = bench.harness.submit_body(&submissions[0]).await;
        assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("denied")), "{}", again.text);
        assert_eq!(bench.standing(&voucher).await, standing("cancelled", 0, &[]));
        // The token that is held for another voucher is not touched.
        assert_eq!(bench.harness.submit_body(&submissions[1]).await.body["status"], "approved");
    }
    // While the database refuses even that, the token stays held, and is discarded by whoever asks next: the agent or its operator.
    for by_operator in [false, true] {
        let voucher = bench.voucher(&release(json!({ "max-tokens": 1 }))).await;
        let held = Pickup::new();
        let submission = held.submission(&presents(&voucher.text, json!({})));
        bench.harness.fail_storing(true);
        assert_eq!(bench.harness.submit_body(&submission).await.code(), "token-not-stored");
        bench.harness.fail_storing(false);
        let refuse =
            "CREATE TRIGGER fail_deny BEFORE UPDATE ON requests WHEN NEW.status = 'denied' BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
        bench.database().execute_batch(refuse).unwrap();
        assert_eq!(bench.cancel(&voucher, Some(json!({ "revoke-tokens": true }))).await.status, StatusCode::OK);
        assert_eq!(bench.harness.submit_body(&submission).await.code(), "token-not-stored");
        bench.database().execute_batch("DROP TRIGGER fail_deny;").unwrap();
        if by_operator {
            let entry = bench.harness.get(&format!("/api/requests/{}", held.id()), Some(&bench.alice)).await.body;
            let answer = bench.harness.approve(&held, &bench.alice, &entry["approved"]).await;
            assert_eq!((answer.status, answer.code()), (StatusCode::CONFLICT, "request-already-decided"), "{}", answer.text);
        }
        assert_eq!(bench.harness.submit_body(&submission).await.body["status"], "denied");
        assert_eq!(bench.standing(&voucher).await, standing("cancelled", 0, &[]));
    }
}

#[tokio::test]
async fn cancelling_and_revoking_take_effect_together_or_not_at_all() {
    let bench = Bench::new().await;
    let voucher = bench.voucher(&release(json!({ "max-tokens": 3 }))).await;
    bench.token(&voucher, json!({})).await;
    let revoke = || Some(json!({ "revoke-tokens": true }));
    for refuse in ["UPDATE ON tokens", "UPDATE ON vouchers"] {
        bench
            .database()
            .execute_batch(&format!("CREATE TRIGGER fail_cancel BEFORE {refuse} BEGIN SELECT RAISE(ABORT, 'disk full'); END;"))
            .unwrap();
        assert_eq!(refusal(&bench.cancel(&voucher, revoke()).await), refused(503, "storage-unavailable", ""));
        bench.database().execute_batch("DROP TRIGGER fail_cancel;").unwrap();
        assert_eq!(bench.standing(&voucher).await, standing("live", 1, &["live"]), "{refuse}");
    }
    assert_eq!(bench.cancel(&voucher, revoke()).await.status, StatusCode::OK);
    assert_eq!(bench.standing(&voucher).await, standing("cancelled", 1, &["revoked"]));
}

/// A cancelling among requests, after each number of them has been answered. Whatever each request came to, no token of the voucher is live afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_with_revocation_leaves_no_live_token_whatever_is_being_signed_at_that_moment() {
    const AT_ONCE: usize = 8;
    let bench = Arc::new(Bench::new().await);
    for answered in (0..AT_ONCE).cycle().take(5 * AT_ONCE) {
        let voucher = Arc::new(bench.voucher(&release(json!({ "valid-for-seconds": 3600 }))).await);
        let mut presenting = tokio::task::JoinSet::new();
        for _ in 0..AT_ONCE {
            let (bench, voucher) = (bench.clone(), voucher.clone());
            presenting.spawn(async move { bench.present(&voucher, json!({})).await });
        }
        let mut answers = Vec::new();
        while answers.len() < answered {
            answers.push(presenting.join_next().await.unwrap().unwrap());
        }
        let cancelled = bench.cancel(&voucher, Some(json!({ "revoke-tokens": true }))).await;
        assert_eq!(cancelled.status, StatusCode::OK);
        answers.extend(presenting.join_all().await);
        for (pickup, answer) in answers {
            let collected = bench.harness.collect(&pickup, 0).await;
            match answer.body["status"].as_str().unwrap_or(answer.code()) {
                "approved" => assert_eq!(collected.body, json!({ "status": "revoked" })),
                "denied" => assert_eq!(collected.body, json!({ "status": "denied" })),
                "voucher-cancelled" => assert_eq!(collected.status, StatusCode::NOT_FOUND),
                other => panic!("{other}: {}", answer.text),
            }
        }
        let (_, _, tokens) = bench.standing(&voucher).await;
        assert!(tokens.len() >= answered && tokens.iter().all(|state| state == "revoked"), "{tokens:?}");
    }
    assert_eq!(bench.harness.get("/api/tokens", Some(&bench.alice)).await.body, json!({ "tokens": [] }));
}

fn requested_voucher(pickup: &Pickup, text: &str, proposed: Value) -> Value {
    let mut body = pickup.submission(&proposed);
    body["kind"] = json!("voucher");
    let hash = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    body["voucher-hash"] = json!(hash.as_ref().iter().map(|byte| format!("{byte:02x}")).collect::<String>());
    body["requested-by"] = json!({ "kind": "t3-thread", "id": "parent-thread" });
    body
}

#[tokio::test]
async fn approval_activates_only_its_voucher_on_the_edited_terms_without_spending_a_use() {
    let bench = Bench::new().await;
    let h = &bench.harness;
    let text = format!("kynes-voucher.{}", "A".repeat(43));
    let other = format!("kynes-voucher.{}", "B".repeat(42) + "A");
    let pickup = Pickup::new();
    let denied = Pickup::new();
    let submitted = requested_voucher(&pickup, &text, release(json!({ "max-tokens": 5, "valid-for-seconds": 600 })));
    let receipt = h.submit_body(&submitted).await;
    assert_eq!(receipt.status, StatusCode::CREATED, "{}", receipt.text);
    assert_eq!(receipt.body.as_object().unwrap().len(), 4);
    let pending = h.collect(&pickup, 0).await;
    assert_eq!(pending.body, json!({ "status": "pending" }));
    let second = requested_voucher(&denied, &other, release(json!({ "max-tokens": 2 })));
    assert_eq!(h.submit_body(&second).await.status, StatusCode::CREATED);
    assert_eq!(h.deny(&denied, &bench.alice).await.status, StatusCode::OK);
    assert_eq!(h.collect(&denied, 0).await.body, json!({ "status": "denied" }));
    for raw in [&text, &other] {
        let unknown = h.submit(&presents(raw, json!({}))).await;
        assert_eq!((unknown.status, unknown.code()), (StatusCode::FORBIDDEN, "voucher-unknown"));
        let duplicate = h.submit_body(&requested_voucher(&Pickup::new(), raw, release(json!({ "max-tokens": 2 })))).await;
        assert_eq!((duplicate.status, duplicate.code()), (StatusCode::CONFLICT, "voucher-hash-in-use"));
    }

    h.advance(time::Duration::seconds(10));
    let terms = with(
        &release(json!({ "max-tokens": 1, "valid-for-seconds": 30 })),
        json!({
            "grants": [grant("merge", "allowed/repo", false)], "lifetime-seconds": 20
        }),
    );
    let no_key = h.sign_in("bob").await;
    assert_eq!(h.approve(&pickup, &no_key, &terms).await.code(), "no-keypair");
    let (first, second) = tokio::join!(h.approve(&pickup, &bench.alice, &terms), h.approve(&pickup, &bench.alice, &terms));
    let (approved, stale) = if first.status == StatusCode::CREATED { (first, second) } else { (second, first) };
    assert_eq!(approved.status, StatusCode::CREATED, "{}", approved.text);
    assert_eq!((stale.status, stale.code()), (StatusCode::CONFLICT, "request-already-decided"));
    let voucher = &approved.body["voucher"];
    assert_eq!(voucher["request-id"], pickup.id());
    assert_eq!(voucher["requested-by"], submitted["requested-by"]);
    assert_eq!(approved.body["request"]["voucher-id"], voucher["id"]);
    assert_eq!(voucher["tokens-used"], 0);
    assert_eq!(bench.keys.signed(), 0);
    assert!(approved.body.get("text").is_none());
    assert_eq!(h.submit_body(&submitted).await.body["status"], "approved");
    let collected = h.collect(&pickup, 0).await;
    assert_eq!(collected.body["voucher"]["operator"], "alice");
    assert_eq!(collected.body["voucher"]["limits"]["max-tokens"], 1);
    assert_eq!(collected.body["voucher"]["limits"]["expires-at"], "2026-12-16T08:00:40Z");
    assert_eq!(collected.body["voucher"]["grants"], terms["grants"]);
    assert_eq!(collected.body["voucher"]["lifetime-seconds"], 20);

    for kind in ["voucher", "template"] {
        let mut improper = requested_voucher(&Pickup::new(), &other, terms.clone());
        improper["kind"] = json!(kind);
        improper["voucher"] = json!(text);
        let answer = h.submit_body(&improper).await;
        assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", answer.text);
    }
    let refused = h.submit(&presents(&text, json!({ "grants": [grant("release", "wyrd-company/kynes", false)] }))).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    let use_it = h.submit(&presents(&text, json!({}))).await;
    assert_eq!((use_it.status, &use_it.body["status"]), (StatusCode::CREATED, &json!("approved")), "{}", use_it.text);
    assert_eq!(bench.keys.signed(), 1);
    assert_eq!(h.submit(&presents(&text, json!({}))).await.code(), "voucher-used-up");
    let used = h.collect(&pickup, 0).await;
    assert_eq!(used.body["status"], "approved");
    assert_eq!(used.body["voucher"]["tokens-used"], 1);
    h.advance(time::Duration::seconds(31));
    assert_eq!(h.collect(&pickup, 0).await.body, json!({ "status": "expired" }));
    let voucher_id = voucher["id"].as_str().unwrap();
    h.post(&format!("/api/vouchers/{voucher_id}/cancel"), &bench.alice, json!({})).await;
    assert_eq!(h.collect(&pickup, 0).await.body, json!({ "status": "cancelled" }));
    assert_eq!(h.submit(&presents(&text, json!({}))).await.code(), "voucher-cancelled");
    for part in [text.as_str(), other.as_str(), &pickup.secret, &denied.secret] {
        assert!(!h.database_text().contains(part));
        assert!(!approved.text.contains(part));
        assert!(!collected.text.contains(part));
    }
}

#[tokio::test]
async fn voucher_requests_snapshot_template_fields_and_require_missing_values_and_limits_at_approval() {
    let bench = Bench::new().await;
    let h = &bench.harness;
    let created = h
        .post(
            "/api/templates",
            &bench.alice,
            json!({
                "scope": "personal", "name": "release", "label": "Release", "lifetime-seconds": 3600,
                "grants": [
                    { "name": "merge", "value": null, "delegable": true },
                    { "name": "merge", "value": null, "delegable": false }
                ],
                "limits": { "valid-for-seconds": 120 }
            }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let pickup = Pickup::new();
    let text = format!("kynes-voucher.{}", "C".repeat(42) + "A");
    let body = requested_voucher(
        &pickup,
        &text,
        json!({
            "template": "alice/release", "grants": [grant("merge", "first/repo", false)],
            "limits": { "max-tokens": 4 }
        }),
    );
    let receipt = h.submit_body(&body).await;
    assert_eq!(receipt.status, StatusCode::CREATED, "{}", receipt.text);
    assert!(!receipt.text.contains("release"));
    let uri = format!("/api/requests/{}", pickup.id());
    let first = h.get(&uri, Some(&bench.alice)).await;
    let requested = &first.body["requested"];
    assert_eq!(requested["grants"][0], grant("merge", "first/repo", true));
    assert!(requested["grants"][1]["value"].is_null());
    assert_eq!(requested["limits"]["max-tokens"], 4);
    assert_eq!(requested["limits"]["valid-for-seconds"], 120);
    assert_eq!(requested["template"]["supplied"], json!(["grants[0].value", "limits.max-tokens"]));
    let bob = h.operator_with_keypair("bob").await;
    assert_eq!(h.get(&uri, Some(&bob)).await.status, StatusCode::NOT_FOUND);
    assert_eq!(h.deny(&pickup, &bob).await.status, StatusCode::NOT_FOUND);
    assert_eq!(h.approve(&pickup, &bob, &release(json!({ "max-tokens": 1 }))).await.status, StatusCode::NOT_FOUND);
    let template_id = created.body["id"].as_str().unwrap();
    h.call(Method::DELETE, &format!("/api/templates/{template_id}"), Some(&bench.alice), None).await;
    assert_eq!(h.get(&uri, Some(&bench.alice)).await.body, first.body);
    let mut approval = requested.clone();
    approval.as_object_mut().unwrap().retain(|name, _| !matches!(name.as_str(), "template" | "requested-by"));
    assert_eq!(h.approve(&pickup, &bench.alice, &approval).await.body["field"], "grants[1].value");
    approval["grants"][1]["value"] = json!("second/repo");
    approval["limits"] = Value::Null;
    assert_eq!(h.approve(&pickup, &bench.alice, &approval).await.body["field"], "limits");
    approval["limits"] = json!({ "max-tokens": 2 });
    assert_eq!(h.approve(&pickup, &bench.alice, &approval).await.status, StatusCode::CREATED);

    let scratch = Pickup::new();
    let proposal = requested_voucher(&scratch, &format!("kynes-voucher.{}", "D".repeat(42) + "A"), json!({"label": "From scratch"}));
    assert_eq!(h.submit_body(&proposal).await.status, StatusCode::CREATED);
    assert_eq!(h.collect(&scratch, 0).await.body, json!({"status": "pending"}));
    assert_eq!(h.approve(&scratch, &bench.alice, &json!({"label": "From scratch"})).await.body["field"], "limits");
}

#[tokio::test]
async fn a_time_override_keeps_the_templates_count_and_a_failed_decision_keeps_the_hash_inactive() {
    let bench = Bench::new().await;
    let h = &bench.harness;
    let template = with(
        &release(json!({ "max-tokens": 5, "valid-for-seconds": 600 })),
        json!({
            "scope": "team", "name": "release"
        }),
    );
    assert_eq!(h.post("/api/templates", &bench.alice, template).await.status, StatusCode::CREATED);
    let text = format!("kynes-voucher.{}", "E".repeat(42) + "A");
    let pickup = Pickup::new();
    let deadline = json!("2026-12-16T08:00:10Z");
    let proposal = requested_voucher(
        &pickup,
        &text,
        json!({
            "template": "release", "limits": { "expires-at": deadline },
            "grants": [grant("merge", "wyrd-company/kynes", false), grant("merge", "another/repo", false)]
        }),
    );
    assert_eq!(h.submit_body(&proposal).await.status, StatusCode::CREATED);
    let uri = format!("/api/requests/{}", pickup.id());
    let request = h.get(&uri, Some(&bench.alice)).await;
    let requested = &request.body["requested"];
    assert_eq!(
        requested["limits"],
        json!({
            "max-tokens": 5, "valid-for-seconds": null, "expires-at": deadline,
        })
    );
    assert_eq!(requested["grants"].as_array().unwrap().len(), 3);
    assert_eq!(requested["grants"][0], grant("merge", "wyrd-company/kynes", true));
    assert_eq!(requested["template"]["supplied"], json!(["grants[2]", "limits.expires-at"]));

    let mut approval = release(requested["limits"].clone());
    h.advance(time::Duration::seconds(11));
    assert_eq!(h.approve(&pickup, &bench.alice, &approval).await.body["field"], "limits.expires-at");
    let connection = rusqlite::Connection::open(h.service.store().path()).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_voucher_decision BEFORE UPDATE OF voucher_id ON requests
         BEGIN SELECT RAISE(ABORT, 'test decision failure'); END;",
        )
        .unwrap();
    approval["limits"] = json!({ "valid-for-seconds": 30 });
    let failed = h.approve(&pickup, &bench.alice, &approval).await;
    assert_eq!((failed.status, failed.code()), (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable"));
    assert_eq!(h.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    assert_eq!(h.submit(&presents(&text, json!({}))).await.code(), "voucher-unknown");
    assert_eq!(h.get("/api/vouchers?state=all", Some(&bench.alice)).await.body, json!({ "vouchers": [] }));
    connection.execute_batch("DROP TRIGGER fail_voucher_decision").unwrap();
    assert_eq!(h.approve(&pickup, &bench.alice, &approval).await.status, StatusCode::CREATED);
    assert_eq!(h.collect(&pickup, 0).await.body["voucher"]["limits"]["expires-at"], "2026-12-16T08:00:41Z");
}

#[tokio::test]
async fn the_request_list_approval_and_pickup_keep_each_kind_distinct() {
    let bench = Bench::new().await;
    let h = &bench.harness;
    let token_terms = harness::release_night("2026-12-17T08:00:00Z");
    let token = h.submit_to_collect(&token_terms).await;
    let voucher = Pickup::new();
    let voucher_terms = release(json!({"max-tokens": 1}));
    let voucher_body = requested_voucher(&voucher, &format!("kynes-voucher.{}", "F".repeat(42) + "A"), voucher_terms.clone());
    assert_eq!(h.submit_body(&voucher_body).await.status, StatusCode::CREATED);
    let template = Pickup::new();
    let template_terms = json!({"name": "release", "label": "Release", "scope": "team"});
    let mut template_body = template.submission(&template_terms);
    template_body["kind"] = json!("template");
    template_body["requested-by"] = json!({"kind": "other", "id": "planner"});
    assert_eq!(h.submit_body(&template_body).await.status, StatusCode::CREATED);

    let kinds = async |path| {
        h.get(path, Some(&bench.alice)).await.body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|request| (request["id"].as_str().unwrap().to_owned(), request["kind"].as_str().unwrap().to_owned()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let expected = std::collections::BTreeMap::from([
        (token.id(), "token".to_owned()),
        (voucher.id(), "voucher".to_owned()),
        (template.id(), "template".to_owned()),
    ]);
    assert_eq!(kinds("/api/requests").await, expected);
    for (kind, pickup, terms) in
        [("token", &token, token_terms), ("voucher", &voucher, voucher_terms), ("template", &template, template_terms)]
    {
        assert_eq!(h.collect(pickup, 0).await.body, json!({"status": "pending"}));
        let approved = h.approve(pickup, &bench.alice, &terms).await;
        assert_eq!(approved.status, StatusCode::CREATED, "{}", approved.text);
        assert_eq!(approved.body["request"]["kind"], kind);
        assert_eq!(approved.body.as_object().unwrap().len(), 2);
        assert!(approved.body.get(kind).is_some());
        let collected = h.collect(pickup, 0).await;
        assert_eq!(collected.body["status"], "approved");
        assert_eq!(collected.body.as_object().unwrap().len(), 2);
        assert!(collected.body.get(kind).is_some());
    }
    assert!(kinds("/api/requests").await.is_empty());
    assert_eq!(kinds("/api/requests?state=all").await, expected);
}
