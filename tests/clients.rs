//! What makes an agent call count: its proof, and the trust that operators give to individual keys and to certificate authorities. Every exchange is held to `docs/specifications/http-api.openapi.yml`.

#[path = "support/harness.rs"]
mod harness;
mod support;

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use harness::*;
use kynes::agent_auth::Call;
use kynes::server::api;
use kynes::server::store::FILE_NAME;
use serde_json::{Value, json};
use ssh_key::PrivateKey;
use ssh_key::certificate::CertType;
use support::ssh::{Claims, Identity, new_nonce, private_key};

const REQUESTS: &str = "/api/agent/requests";
const TEMPLATES: &str = "/api/agent/templates";
const ENROLL: &str = "/api/agent/enroll";

const UNAUTHORIZED: (StatusCode, &str) = (StatusCode::UNAUTHORIZED, "client-unauthorized");
const OK: (StatusCode, &str) = (StatusCode::OK, "");

/// The keys that nobody knows at the start, by the seed they are made from. The harness has 1 and 2.
const STRANGER: u8 = 10;
const CA: u8 = 100;

fn proposed() -> Value {
    release_night("2036-01-01T08:00:00Z")
}

fn outcome(answer: &Answer) -> (StatusCode, &str) {
    (answer.status, answer.code())
}

impl Harness {
    async fn templates_as(&self, signer: &Identity) -> Answer {
        self.signed_call(Method::GET, TEMPLATES, Some(signer), None).await
    }

    async fn enroll(&self, signer: &Identity, body: Value) -> Answer {
        self.signed_call(Method::POST, ENROLL, Some(signer), Some(body)).await
    }

    async fn enrollment(&self, signer: &Identity) -> Answer {
        self.signed_call(Method::GET, ENROLL, Some(signer), None).await
    }

    async fn keys(&self, session: &Session) -> Vec<Value> {
        self.get("/api/client-keys", Some(session)).await.body["client-keys"].as_array().unwrap().clone()
    }

    async fn cas(&self, session: &Session) -> Vec<Value> {
        self.get("/api/client-cas", Some(session)).await.body["client-cas"].as_array().unwrap().clone()
    }

    async fn decide(&self, session: &Session, id: &str, decision: &str, body: Value) -> Answer {
        self.post(&format!("/api/client-keys/{id}/{decision}"), session, body).await
    }

    /// Enrolls the key of `signer` and approves it as `name`. Returns its id.
    async fn approved(&self, session: &Session, signer: &Identity, name: &str) -> String {
        let enrolled = self.enroll(signer, json!({})).await;
        let id = enrolled.body["id"].as_str().unwrap().to_owned();
        assert_eq!(self.decide(session, &id, "approve", json!({ "label": name })).await.status, StatusCode::OK);
        id
    }

    /// Trusts the CA with this public key, and returns its id.
    async fn trust(&self, session: &Session, ca: &PrivateKey, allowed: Option<Value>) -> String {
        let mut body = json!({ "label": "Tools", "public-key": Identity::of(ca.clone()).line() });
        if let Some(allowed) = allowed {
            body["allowed-principals"] = allowed;
        }
        let added = self.post("/api/client-cas", session, body).await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.text);
        added.body["id"].as_str().unwrap().to_owned()
    }

    async fn remove_ca(&self, session: &Session, id: &str) -> Answer {
        self.call(Method::DELETE, &format!("/api/client-cas/{id}"), Some(session), Some(json!({}))).await
    }

    fn unix(&self) -> u64 {
        self.now().unix_timestamp().try_into().unwrap()
    }
}

/// A request with these headers, as JSON.
fn request(method: &Method, uri: &str, headers: &[(&str, String)], body: &str) -> Request<Body> {
    let mut request = Request::builder().method(method.clone()).uri(uri).header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    request.body(Body::from(body.to_owned())).unwrap()
}

// The proof.

#[tokio::test]
async fn every_agent_path_needs_a_proof_and_every_refusal_reads_the_same() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let endpoints = harness.openapi.agent_endpoints();
    let served = api::endpoints().iter().filter(|(_, path)| path.starts_with("/api/agent/")).count();
    assert_eq!((endpoints.len(), served), (5, 5), "{endpoints:?}");
    let before = harness.database_text();
    let workspace = WORKSPACE.identity();
    let mut texts = BTreeSet::new();
    // Paths and methods that do not exist are refused in the same way, so the answer says nothing about what does.
    let unknown =
        ["GET /api/agent/requests", "DELETE /api/agent/enroll", "PATCH /api/agent/requests", "GET /api/agent/nothing", "GET /api/agent/"];
    for endpoint in endpoints.iter().map(String::as_str).chain(unknown) {
        let (method, uri) = endpoint.split_once(' ').unwrap();
        let (method, uri) = (method.parse::<Method>().unwrap(), uri.replace("{id}", "0123456789abcdef0123456789abcdef"));
        let body = if method == Method::POST { submission(&proposed()).to_string() } else { String::new() };
        let good = || harness.proof(&workspace, &method, &uri, body.as_bytes()).to_vec();
        let with = |name: &str, change: &dyn Fn(&str) -> String| {
            let mut headers = good();
            let header = headers.iter_mut().find(|(header, _)| *header == name).unwrap();
            header.1 = change(&header.1);
            headers
        };
        let without = |name: &str| good().into_iter().filter(|(header, _)| *header != name).collect::<Vec<_>>();
        let twice = |name: &str| {
            let headers = good();
            let again = headers.iter().find(|(header, _)| *header == name).unwrap().clone();
            [headers, vec![again]].concat()
        };
        let mut cases = vec![Vec::new(), vec![("authorization", "Basic d29ya3NwYWNlOnNlY3JldA==".to_owned())]];
        for name in ["kynes-timestamp", "kynes-nonce", "kynes-signature"] {
            cases.extend([without(name), twice(name), with(name, &|_| String::new()), with(name, &|value| format!("{value}x"))]);
        }
        cases.extend([
            with("kynes-timestamp", &|value| format!("0{value}")),
            with("kynes-timestamp", &|value| format!("+{value}")),
            with("kynes-timestamp", &|value| format!("-{value}")),
            with("kynes-timestamp", &|value| format!("{value}.0")),
            with("kynes-timestamp", &|value| (value.parse::<i64>().unwrap() + 1).to_string()),
            with("kynes-nonce", &|_| new_nonce()),
            with("kynes-nonce", &|value| format!("{value}==")),
            with("kynes-nonce", &|value| value[..value.len() - 2].to_owned()),
            with("kynes-signature", &|value| value.trim_end_matches('=').to_owned() + "A"),
            with("kynes-signature", &|value| format!("-----BEGIN SSH SIGNATURE-----{value}")),
        ]);
        for headers in &cases {
            let answer = harness.send(request(&method, &uri, headers, &body), None).await;
            assert_eq!(outcome(&answer), UNAUTHORIZED, "{endpoint} {headers:?}");
            assert_eq!(answer.headers[header::CACHE_CONTROL], "no-store");
            texts.insert(answer.text);
        }
        // A session is no proof, even from the service's own origin.
        let answer = harness.call(method.clone(), &uri, Some(&alice), None).await;
        assert_eq!(outcome(&answer), UNAUTHORIZED, "{endpoint} with a session");
        texts.insert(answer.text);
    }
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert_eq!(harness.database_text(), before);
}

#[tokio::test]
async fn a_proof_is_for_one_call_and_names_each_part_of_it() {
    let harness = Harness::new();
    let workspace = WORKSPACE.identity();
    // The harness makes the key of the client `workspace` from the seed 1.
    let certified = Identity::certified(1, &private_key(CA), &Claims::default());
    assert_eq!(certified.fingerprint(), workspace.fingerprint());
    let body = submission(&proposed()).to_string();
    let before = harness.database_text();
    let (now, nonce) = (harness.now().unix_timestamp().to_string(), new_nonce());
    let call = Call { method: "POST", origin: PUBLIC_URL, target: REQUESTS, body: body.as_bytes(), timestamp: &now, nonce: &nonce };
    let send = |signature: String| {
        let headers = [("kynes-timestamp", now.clone()), ("kynes-nonce", nonce.clone()), ("kynes-signature", signature)];
        harness.send(request(&Method::POST, REQUESTS, &headers, &body), None)
    };
    let (later, other_nonce) = ((harness.now().unix_timestamp() + 1).to_string(), new_nonce());
    let others = [
        Call { method: "GET", ..call },
        Call { method: "post", ..call },
        Call { origin: "https://elsewhere.example.com", ..call },
        Call { origin: "https://kynes.example.com/", ..call },
        Call { origin: "http://kynes.example.com", ..call },
        Call { target: TEMPLATES, ..call },
        Call { target: "/api/agent/requests?", ..call },
        Call { target: "/kynes/api/agent/requests", ..call },
        Call { body: b"{}", ..call },
        Call { timestamp: &later, ..call },
        Call { nonce: &other_nonce, ..call },
    ];
    for other in &others {
        assert_eq!(outcome(&send(workspace.signature(other)).await), UNAUTHORIZED, "{other:?}");
    }
    // The envelope of its certificate, whose CA nobody trusts, does not count although the key in it is approved.
    assert_eq!(outcome(&send(certified.signature(&call)).await), UNAUTHORIZED);
    assert_eq!(harness.database_text(), before);
    // None of these used the nonce, so the good one is still new.
    assert_eq!(send(workspace.signature(&call)).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn the_target_is_signed_as_it_is_sent_with_the_path_that_the_service_is_published_under() {
    let harness = Harness::at(
        "https://kynes.example.com:8443/at/kynes/",
        tempfile::tempdir().unwrap(),
        Arc::new(kynes::server::custody::Memory::new()),
    );
    let workspace = WORKSPACE.identity();
    let origin = "https://kynes.example.com:8443";
    let send = async |origin: &str, target: &str, uri: &str| {
        let headers = workspace.headers("GET", origin, target, b"", harness.now().unix_timestamp());
        outcome_of(&harness.send(request(&Method::GET, uri, &headers, ""), None).await)
    };
    assert_eq!(send(origin, "/at/kynes/api/agent/templates", TEMPLATES).await, "200 ");
    // Nothing is decoded, sorted or left out.
    let odd = "/api/agent/templates?b=%2F&a=1&a=1&&c";
    assert_eq!(send(origin, &format!("/at/kynes{odd}"), odd).await, "200 ");
    for (origin, target, uri) in [
        (origin, TEMPLATES, TEMPLATES),
        ("https://kynes.example.com", "/at/kynes/api/agent/templates", TEMPLATES),
        (origin, "/at/kynes/api/agent/templates?b=/&a=1&a=1&&c", odd),
        (origin, "/at/kynes/api/agent/templates?a=1&a=1&b=%2F&&c", odd),
        (origin, "/at/kynes//api/agent/templates", TEMPLATES),
    ] {
        assert_eq!(send(origin, target, uri).await, "401 client-unauthorized", "{target} for {uri}");
    }
}

fn outcome_of(answer: &Answer) -> String {
    format!("{} {}", answer.status.as_u16(), answer.code())
}

#[tokio::test]
async fn a_proof_counts_for_a_minute_either_way_and_once() {
    let harness = Harness::new();
    let workspace = WORKSPACE.identity();
    let now = harness.now().unix_timestamp();
    for (at, expected) in [(now - 61, UNAUTHORIZED), (now - 60, OK), (now + 60, OK), (now + 61, UNAUTHORIZED)] {
        let headers = workspace.headers("GET", PUBLIC_URL, TEMPLATES, b"", at);
        let send = || harness.send(request(&Method::GET, TEMPLATES, &headers, ""), None);
        assert_eq!(outcome(&send().await), expected, "{}", at - now);
        assert_eq!(outcome(&send().await), UNAUTHORIZED, "{} again", at - now);
    }

    // Of the same call at once, one is taken.
    let pickup = Pickup::new();
    let body = pickup.submission(&proposed());
    let text = body.to_string();
    let headers = harness.proof(&workspace, &Method::POST, REQUESTS, text.as_bytes());
    let send = || harness.send(request(&Method::POST, REQUESTS, &headers, &text), None);
    let answers = tokio::join!(send(), send(), send(), send());
    let mut statuses = [answers.0.status, answers.1.status, answers.2.status, answers.3.status].map(|status| status.as_u16());
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 401, 401, 401]);
    // The same body with a new proof is the same submission.
    let again = harness.submit_body(&body).await;
    assert_eq!((again.status, &again.body["id"]), (StatusCode::OK, &json!(pickup.id())));
}

#[tokio::test]
async fn what_a_proven_call_holds_is_checked_before_it_is_parsed() {
    let harness = Harness::new();
    let workspace = WORKSPACE.identity();
    let send = async |method: Method, uri: &str, kind: Option<&str>, encoding: Option<&str>, body: String| {
        let mut request = Request::builder().method(method.clone()).uri(uri);
        for (name, value) in harness.proof(&workspace, &method, uri, body.as_bytes()) {
            request = request.header(name, value);
        }
        for (name, value) in [(header::CONTENT_TYPE, kind), (header::CONTENT_ENCODING, encoding)] {
            if let Some(value) = value {
                request = request.header(name, value);
            }
        }
        outcome_of(&harness.send(request.body(Body::from(body)).unwrap(), None).await)
    };
    let json = Some("application/json");
    let body = || submission(&proposed()).to_string();
    assert_eq!(send(Method::GET, TEMPLATES, None, None, String::new()).await, "200 ");
    assert_eq!(send(Method::GET, TEMPLATES, json, None, "{}".to_owned()).await, "400 bad-request");
    for encoding in ["gzip", "identity"] {
        assert_eq!(send(Method::POST, REQUESTS, json, Some(encoding), body()).await, "400 bad-request");
    }
    for kind in [None, Some("text/plain")] {
        assert_eq!(send(Method::POST, REQUESTS, kind, None, body()).await, "415 not-json");
    }
    assert_eq!(send(Method::POST, REQUESTS, json, None, "{".to_owned()).await, "400 bad-request");
    let padded = |length: usize| format!("{body}{}", " ".repeat(length - body().len()), body = body());
    assert_eq!(send(Method::POST, REQUESTS, json, None, padded(65_536)).await, "201 ");
    assert_eq!(send(Method::POST, REQUESTS, json, None, padded(65_537)).await, "400 bad-request");
    // A path or a method that does not exist is told to whoever is trusted.
    assert_eq!(send(Method::GET, "/api/agent/nothing", None, None, String::new()).await, "404 not-found");
    assert_eq!(send(Method::DELETE, ENROLL, None, None, String::new()).await, "405 method-not-allowed");
}

#[tokio::test]
async fn a_store_that_fails_is_no_refusal() {
    let harness = Harness::new();
    let connection = rusqlite::Connection::open(harness.state_dir.path().join(FILE_NAME)).unwrap();
    connection.execute_batch("DROP TABLE client_keys").unwrap();
    let answer = harness.templates_as(&WORKSPACE.identity()).await;
    assert_eq!(outcome(&answer), (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable"));
}

// Keys and certificates.

#[tokio::test]
async fn keys_and_certificates_of_every_kind_that_openssh_makes_are_accepted() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    harness.trust(&alice, &PrivateKey::read_openssh_file(support::ssh::fixture("ca")).unwrap(), None).await;
    for name in ["ed25519", "p256", "p384", "p521", "rsa"] {
        let certified = Identity::from_fixtures(name, true);
        assert_eq!(outcome(&harness.templates_as(&certified).await), OK, "{name}");
        let plain = Identity::from_fixtures(name, false);
        assert_eq!(outcome(&harness.templates_as(&plain).await), UNAUTHORIZED, "the certificate vouches for itself alone: {name}");
        harness.approved(&alice, &plain, &format!("plain-{name}")).await;
        for (signer, client) in [(&plain, format!("plain-{name}")), (&certified, "tools".to_owned())] {
            let submitted = harness.signed_call(Method::POST, REQUESTS, Some(signer), Some(submission(&proposed()))).await;
            assert_eq!(submitted.status, StatusCode::CREATED, "{name}: {}", submitted.text);
            let seen = harness.get(&format!("/api/requests/{}", submitted.body["id"].as_str().unwrap()), Some(&alice)).await;
            assert_eq!(seen.body["client"], client);
        }
    }
}

#[tokio::test]
async fn a_certificate_counts_only_when_everything_in_it_does() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    // It may name anyone, so that nothing but the certificate itself is why one is refused.
    let ca = private_key(CA);
    harness.trust(&alice, &ca, None).await;
    let now = harness.unix();
    let with = |claims: Claims| Identity::certified(STRANGER, &ca, &claims);
    let long: &'static str = Box::leak("a".repeat(64).into_boxed_str());
    let good = [
        Claims::default(),
        Claims { principals: vec!["build_box"], ..Claims::default() },
        Claims { after: now, before: now + 1, ..Claims::default() },
    ];
    for (index, claims) in good.into_iter().enumerate() {
        assert_eq!(outcome(&harness.templates_as(&with(claims)).await), OK, "good {index}");
    }
    let bad = [
        ("a host's", Claims { kind: CertType::Host, ..Claims::default() }),
        ("expired", Claims { before: now, ..Claims::default() }),
        ("not valid yet", Claims { after: now + 1, ..Claims::default() }),
        ("with a critical option", Claims { critical: vec!["force-command"], ..Claims::default() }),
        ("with an unknown critical option", Claims { critical: vec!["x@example.com"], ..Claims::default() }),
        ("for anyone", Claims { principals: vec![], ..Claims::default() }),
        ("for two", Claims { principals: vec!["tools", "build_box"], ..Claims::default() }),
        ("for the same one twice", Claims { principals: vec!["tools", "tools"], ..Claims::default() }),
        ("for all", Claims { principals: vec!["*"], ..Claims::default() }),
        ("for some", Claims { principals: vec!["tool*"], ..Claims::default() }),
        ("in upper case", Claims { principals: vec!["Tools"], ..Claims::default() }),
        ("too long", Claims { principals: vec![long], ..Claims::default() }),
    ];
    for (what, claims) in bad {
        assert_eq!(outcome(&harness.templates_as(&with(claims)).await), UNAUTHORIZED, "a certificate {what}");
    }
    let unknown = Identity::certified(STRANGER, &private_key(CA + 1), &Claims::default());
    assert_eq!(outcome(&harness.templates_as(&unknown).await), UNAUTHORIZED, "from an unknown CA");
    // One that says it is from the trusted CA, with a signature that is not its own.
    let kynes::agent_auth::ClientKey::Certificate(trusted) = with(Claims::default()).key else { panic!() };
    let mut forged = trusted.to_bytes().unwrap();
    let at = forged.windows(5).position(|window| window == b"tools").unwrap();
    forged[at..at + 5].copy_from_slice(b"toolz");
    let forged = kynes::agent_auth::ClientKey::from_blob(&forged).expect("it is written as a certificate is");
    let forged = Identity { private: private_key(STRANGER), key: forged };
    assert_eq!(outcome(&harness.templates_as(&forged).await), UNAUTHORIZED, "with a changed principal");
}

#[tokio::test]
async fn a_ca_with_an_allowlist_names_only_the_clients_in_it() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let ca = private_key(CA);
    harness.trust(&alice, &ca, Some(json!(["tools", "build_box"]))).await;
    for (principal, expected) in
        [("tools", OK), ("build_box", OK), ("other", UNAUTHORIZED), ("tool", UNAUTHORIZED), ("tools2", UNAUTHORIZED)]
    {
        let signer = Identity::certified(STRANGER, &ca, &Claims { principals: vec![principal], ..Claims::default() });
        assert_eq!(outcome(&harness.templates_as(&signer).await), expected, "{principal}");
    }
}

#[tokio::test]
async fn a_revoked_key_is_refused_with_a_certificate_too() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let ca = private_key(CA);
    harness.trust(&alice, &ca, None).await;
    let plain = Identity::plain(STRANGER);
    let certified = Identity::certified(STRANGER, &ca, &Claims::default());
    let id = harness.approved(&alice, &plain, "build-box").await;
    assert_eq!([outcome(&harness.templates_as(&plain).await), outcome(&harness.templates_as(&certified).await)], [OK, OK]);
    let revoked = harness.decide(&alice, &id, "revoke", json!({})).await;
    assert_eq!(
        (revoked.status, &revoked.body["status"], &revoked.body["revoked-by"]),
        (StatusCode::OK, &json!("revoked"), &json!("alice"))
    );
    for signer in [&plain, &certified] {
        assert_eq!(outcome(&harness.templates_as(signer).await), UNAUTHORIZED);
    }
}

// Enrollment.

#[tokio::test]
async fn a_key_enrolls_is_approved_and_submits_and_once_revoked_never_again() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let bob = harness.sign_in("bob").await;
    let box_key = Identity::plain(STRANGER);
    let before = harness.keys(&alice).await.len();
    assert_eq!(outcome(&harness.enrollment(&box_key).await), (StatusCode::NOT_FOUND, "not-found"));
    assert_eq!(harness.keys(&alice).await.len(), before, "looking enrolls nothing");

    let enrolled = harness.enroll(&box_key, json!({ "label": "proposed-name" })).await;
    let id = enrolled.body["id"].as_str().unwrap().to_owned();
    let pending = json!({ "id": id, "fingerprint": box_key.fingerprint(), "status": "pending", "label": "proposed-name" });
    assert_eq!((enrolled.status, &enrolled.body), (StatusCode::CREATED, &pending));
    // Sent again it is as it was, whatever is proposed now.
    let again = harness.enroll(&box_key, json!({ "label": "another-name" })).await;
    assert_eq!((again.status, &again.body), (StatusCode::OK, &pending));
    assert_eq!(harness.enrollment(&box_key).await.body, pending);
    assert_eq!(outcome(&harness.enrollment(&Identity::plain(STRANGER + 1)).await), (StatusCode::NOT_FOUND, "not-found"), "another signer");
    // A pending key is not trusted, and a call with it leaves nothing.
    let refused = harness.signed_call(Method::POST, REQUESTS, Some(&box_key), Some(submission(&proposed()))).await;
    assert_eq!(outcome(&refused), UNAUTHORIZED);
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body, json!({ "requests": [] }));

    let approved = harness.decide(&bob, &id, "approve", json!({ "label": "build-box" })).await;
    let entry = json!({
        "id": id, "public-key": box_key.line(), "fingerprint": box_key.fingerprint(), "status": "approved", "label": "build-box",
        "created-at": "2026-12-16T08:00:00Z", "approved-by": "bob", "approved-at": "2026-12-16T08:00:00Z", "revoked-by": null, "revoked-at": null,
    });
    assert_eq!((approved.status, &approved.body), (StatusCode::OK, &entry));
    assert!(harness.keys(&alice).await.contains(&entry), "every operator sees it");
    let known = harness.enroll(&box_key, json!({})).await;
    assert_eq!((known.status, &known.body["status"], &known.body["label"]), (StatusCode::OK, &json!("approved"), &json!("build-box")));
    let submitted = harness.signed_call(Method::POST, REQUESTS, Some(&box_key), Some(submission(&proposed()))).await;
    assert_eq!(submitted.status, StatusCode::CREATED);

    // Revoking is for good, also after a restart, and changes no request.
    let revoked = harness.decide(&alice, &id, "revoke", json!({})).await;
    harness.advance(time::Duration::minutes(5));
    assert_eq!(harness.decide(&bob, &id, "revoke", json!({})).await.body, revoked.body, "revoking twice is not an error");
    let harness = Harness::open(harness.stop());
    let alice = harness.sign_in("alice").await;
    for answer in [harness.enroll(&box_key, json!({})).await, harness.enrollment(&box_key).await] {
        assert_eq!(outcome(&answer), (StatusCode::FORBIDDEN, "client-revoked"));
    }
    assert_eq!(outcome(&harness.templates_as(&box_key).await), UNAUTHORIZED);
    let request = harness.get(&format!("/api/requests/{}", submitted.body["id"].as_str().unwrap()), Some(&alice)).await;
    assert_eq!((&request.body["client"], &request.body["status"]), (&json!("build-box"), &json!("pending")));
}

#[tokio::test]
async fn a_rejected_key_enrolls_again_under_another_id_that_an_old_decision_does_not_reach() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let key = Identity::plain(STRANGER);
    let first = harness.enroll(&key, json!({})).await.body["id"].as_str().unwrap().to_owned();
    assert_eq!(harness.decide(&alice, &first, "reject", json!({})).await.status, StatusCode::NO_CONTENT);
    assert_eq!(outcome(&harness.enrollment(&key).await), (StatusCode::NOT_FOUND, "not-found"));
    let second = harness.enroll(&key, json!({})).await;
    assert_eq!((second.status, second.body["id"] == json!(first)), (StatusCode::CREATED, false));
    for decision in ["approve", "reject", "revoke"] {
        let body = if decision == "approve" { json!({ "label": "x" }) } else { json!({}) };
        assert_eq!(outcome(&harness.decide(&alice, &first, decision, body).await), (StatusCode::NOT_FOUND, "not-found"), "{decision}");
    }
    assert_eq!(harness.enrollment(&key).await.body["status"], "pending");

    // Each other decision that does not fit is refused, and changes nothing.
    let id = second.body["id"].as_str().unwrap();
    let conflict = (StatusCode::CONFLICT, "client-key-state");
    assert_eq!(outcome(&harness.decide(&alice, id, "revoke", json!({})).await), conflict);
    assert_eq!(harness.decide(&alice, id, "approve", json!({ "label": "x" })).await.status, StatusCode::OK);
    assert_eq!(outcome(&harness.decide(&alice, id, "approve", json!({ "label": "y" })).await), conflict);
    assert_eq!(outcome(&harness.decide(&alice, id, "reject", json!({})).await), conflict);
    assert_eq!(harness.decide(&alice, id, "revoke", json!({})).await.status, StatusCode::OK);
    assert_eq!(outcome(&harness.decide(&alice, id, "approve", json!({ "label": "y" })).await), conflict);
}

#[tokio::test]
async fn an_approval_needs_a_valid_name_whether_one_was_proposed_or_not() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let longest = "a".repeat(63);
    for (seed, proposal, name) in
        [(20, json!({ "label": "build-box" }), "build-box"), (21, json!({ "label": "x" }), "build_box"), (22, json!({}), &longest)]
    {
        let key = Identity::plain(seed);
        let id = harness.enroll(&key, proposal.clone()).await.body["id"].as_str().unwrap().to_owned();
        let too_long = "a".repeat(64);
        for bad in
            [json!({}), json!({ "label": null }), json!({ "label": "" }), json!({ "label": "Build Box" }), json!({ "label": too_long })]
        {
            let refused = harness.decide(&alice, &id, "approve", bad.clone()).await;
            assert_eq!(outcome(&refused), (StatusCode::UNPROCESSABLE_ENTITY, "invalid-request"), "{bad}");
            assert_eq!(refused.body["field"], "label", "{bad}");
            let kept = harness.enrollment(&key).await.body;
            assert_eq!((&kept["status"], &kept["label"]), (&json!("pending"), &proposal["label"]), "{bad}");
        }
        let approved = harness.decide(&alice, &id, "approve", json!({ "label": name })).await;
        assert_eq!((approved.status, &approved.body["label"]), (StatusCode::OK, &json!(name)));
    }
    // The same name twice is fine, because trust is in the key.
    harness.approved(&alice, &Identity::plain(23), "build-box").await;
}

#[tokio::test]
async fn an_enrollment_takes_only_a_plain_key_and_a_proposed_name() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let ca = private_key(CA);
    harness.trust(&alice, &ca, None).await;
    let before = harness.keys(&alice).await;
    let certified = Identity::certified(STRANGER, &ca, &Claims::default());
    assert_eq!(outcome(&harness.enroll(&certified, json!({})).await), UNAUTHORIZED);
    assert_eq!(outcome(&harness.enrollment(&certified).await), UNAUTHORIZED);

    let key = Identity::plain(STRANGER);
    for (body, field) in [
        (json!({ "label": "Build Box" }), "label"),
        (json!({ "label": null }), "label"),
        (json!({ "label": 5 }), "label"),
        (json!({ "id": "x" }), "id"),
        (json!({ "label": "x", "public-key": key.line() }), "public-key"),
    ] {
        let refused = harness.enroll(&key, body.clone()).await;
        assert_eq!(
            (outcome(&refused), &refused.body["field"]),
            ((StatusCode::UNPROCESSABLE_ENTITY, "invalid-request"), &json!(field)),
            "{body}"
        );
    }
    for uri in ["/api/agent/enroll?", "/api/agent/enroll?id=x"] {
        for (method, body) in [(Method::GET, None), (Method::POST, Some(json!({})))] {
            let refused = harness.signed_call(method, uri, Some(&key), body).await;
            assert_eq!(outcome(&refused), (StatusCode::BAD_REQUEST, "bad-request"), "{uri}");
        }
    }
    assert_eq!(harness.keys(&alice).await, before);
}

#[tokio::test]
async fn no_more_than_256_keys_wait_at_once() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    // All but the last two rooms are taken, and more than two keys race for those.
    let connection = rusqlite::Connection::open(harness.state_dir.path().join(FILE_NAME)).unwrap();
    for number in 0..254 {
        connection
            .execute(
                "INSERT INTO client_keys (id, public_key, fingerprint, status, created_at) VALUES (?1, 'ssh-ed25519 AAAA', ?2, 'pending', 1)",
                [format!("{number:0>31}k"), format!("SHA256:{number:043}")],
            )
            .unwrap();
    }
    let keys: Vec<Identity> = (20..26).map(Identity::plain).collect();
    let race = tokio::join!(
        harness.enroll(&keys[0], json!({})),
        harness.enroll(&keys[1], json!({})),
        harness.enroll(&keys[2], json!({})),
        harness.enroll(&keys[3], json!({})),
    );
    let race = [race.0, race.1, race.2, race.3];
    let added: Vec<usize> = (0..4).filter(|at| race[*at].status == StatusCode::CREATED).collect();
    assert_eq!(added.len(), 2, "{race:?}");
    let full = (StatusCode::TOO_MANY_REQUESTS, "enrollment-full");
    assert_eq!(race.iter().filter(|answer| outcome(answer) == full).count(), 2, "{race:?}");
    // One that is in keeps its place, and a decision makes room.
    let waiting = &keys[added[0]];
    assert_eq!(harness.enroll(waiting, json!({})).await.status, StatusCode::OK);
    assert_eq!(outcome(&harness.enroll(&keys[4], json!({})).await), full);
    let id = race[added[0]].body["id"].as_str().unwrap();
    assert_eq!(harness.decide(&alice, id, "approve", json!({ "label": "x" })).await.status, StatusCode::OK);
    assert_eq!(harness.enroll(waiting, json!({})).await.status, StatusCode::OK);
    assert_eq!(harness.enroll(&keys[4], json!({})).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn proofs_of_enrolling_keys_take_no_room_from_other_keys_or_from_clients() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let noisy = Identity::plain(STRANGER);
    let id = harness.enroll(&noisy, json!({})).await.body["id"].as_str().unwrap().to_owned();
    let first = harness.proof(&noisy, &Method::GET, ENROLL, b"");
    let send = || harness.send(request(&Method::GET, ENROLL, &first, ""), None);
    assert_eq!(outcome(&send().await), OK);
    // 128 in all, by either method, whether it is approved meanwhile or not.
    for _ in 2..128 {
        assert_eq!(outcome(&harness.enrollment(&noisy).await), OK);
    }
    assert_eq!(harness.decide(&alice, &id, "approve", json!({ "label": "noisy" })).await.status, StatusCode::OK);
    let full = (StatusCode::SERVICE_UNAVAILABLE, "replay-cache-full");
    assert_eq!(outcome(&harness.enrollment(&noisy).await), full);
    assert_eq!(outcome(&harness.enroll(&noisy, json!({})).await), full);
    assert_eq!(outcome(&send().await), UNAUTHORIZED, "one that was used is known still, and the approval gave it no other cache");
    assert_eq!(harness.enroll(&Identity::plain(STRANGER + 1), json!({})).await.status, StatusCode::CREATED);
    assert_eq!(outcome(&harness.templates_as(&noisy).await), OK, "it has room for its other calls");
    harness.advance(time::Duration::seconds(61));
    assert_eq!(outcome(&harness.enrollment(&noisy).await), OK);
}

#[tokio::test]
async fn trusted_clients_go_on_when_enrolling_keys_have_filled_all_of_their_room() {
    const ROOM: u8 = 4;
    let harness =
        Harness::with_service(PUBLIC_URL, tempfile::tempdir().unwrap(), Arc::new(kynes::server::custody::Memory::new()), |service| {
            service.with_enrolling_room(ROOM.into())
        });
    let alice = harness.operator_with_keypair("alice").await;
    let ca = private_key(CA);
    harness.trust(&alice, &ca, None).await;
    // Many keys with one proof each, by either method. None is near the limit of one key.
    let first = Identity::plain(STRANGER);
    let headers = harness.proof(&first, &Method::GET, ENROLL, b"");
    let send = || harness.send(request(&Method::GET, ENROLL, &headers, ""), None);
    let absent = (StatusCode::NOT_FOUND, "not-found");
    assert_eq!(outcome(&send().await), absent);
    for seed in 1..ROOM {
        assert_eq!(harness.enroll(&Identity::plain(STRANGER + seed), json!({})).await.status, StatusCode::CREATED);
    }
    let full = (StatusCode::SERVICE_UNAVAILABLE, "replay-cache-full");
    let late = Identity::plain(STRANGER + ROOM);
    let enrolled = harness.keys(&alice).await;
    // Also for a trusted client that looks at its own enrollment, which gets no room elsewhere.
    for signer in [&late, &WORKSPACE.identity()] {
        assert_eq!(outcome(&harness.enroll(signer, json!({})).await), full);
        assert_eq!(outcome(&harness.enrollment(signer).await), full);
    }
    assert_eq!(harness.keys(&alice).await, enrolled, "nothing was stored");
    assert_eq!(outcome(&send().await), UNAUTHORIZED, "one that was used is known still");

    for signer in [&WORKSPACE.identity(), &Identity::certified(STRANGER, &ca, &Claims::default())] {
        assert_eq!(outcome(&harness.templates_as(signer).await), OK);
        let pickup = Pickup::new();
        let body = pickup.submission(&proposed());
        assert_eq!(harness.signed_call(Method::POST, REQUESTS, Some(signer), Some(body)).await.status, StatusCode::CREATED);
        assert_eq!(harness.approve(&pickup, &alice, &proposed()).await.status, StatusCode::CREATED);
        let body = json!({ "pickup-secret": pickup.secret });
        let collected = harness.signed_call(Method::POST, &pickup.uri(), Some(signer), Some(body)).await;
        assert_eq!(collected.body["status"], "approved", "{}", collected.text);
    }
    harness.advance(time::Duration::seconds(61));
    assert_eq!(harness.enroll(&late, json!({})).await.status, StatusCode::CREATED);
}

// Trust that ends while a pickup waits.

/// Submits a request, has `signer` wait for its result, and makes `change` meanwhile. Returns the answer to the pickup.
async fn waiting(harness: &Harness, signer: &Identity, pickup: &Pickup, change: impl Future<Output = ()>) -> Answer {
    let started = Instant::now();
    let body = json!({ "pickup-secret": pickup.secret, "wait-seconds": 30 });
    let change = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        change.await;
    };
    let uri = pickup.uri();
    let (answer, ()) = tokio::join!(harness.signed_call(Method::POST, &uri, Some(signer), Some(body)), change);
    assert!(started.elapsed() < Duration::from_secs(10), "it was held for {:?}", started.elapsed());
    answer
}

#[track_caller]
fn assert_nothing_delivered(answer: &Answer) {
    assert_eq!(outcome(answer), UNAUTHORIZED, "{}", answer.text);
    assert!(answer.body.get("status").is_none() && answer.body.get("token").is_none(), "{}", answer.text);
}

#[tokio::test]
async fn a_pickup_whose_signer_loses_its_trust_while_it_waits_ends_at_once_without_a_result() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let ca = private_key(CA);
    let ca_id = harness.trust(&alice, &ca, None).await;
    let pickup = harness.submit_to_collect(&proposed()).await;

    let plain = Identity::plain(STRANGER);
    let id = harness.approved(&alice, &plain, "build-box").await;
    let revoke = async { assert_eq!(harness.decide(&alice, &id, "revoke", json!({})).await.status, StatusCode::OK) };
    assert_nothing_delivered(&waiting(&harness, &plain, &pickup, revoke).await);

    // A certificate of a key that is revoked.
    let certified = Identity::certified(STRANGER + 1, &ca, &Claims::default());
    let id = harness.approved(&alice, &Identity::plain(STRANGER + 1), "build-box").await;
    let revoke = async { assert_eq!(harness.decide(&alice, &id, "revoke", json!({})).await.status, StatusCode::OK) };
    assert_nothing_delivered(&waiting(&harness, &certified, &pickup, revoke).await);

    // A certificate that ends. Nobody tells the service, which looks at its own clock when the time has come.
    let ending = Identity::certified(STRANGER + 2, &ca, &Claims { before: harness.unix() + 2, ..Claims::default() });
    let end = async { harness.advance(time::Duration::seconds(2)) };
    assert_nothing_delivered(&waiting(&harness, &ending, &pickup, end).await);

    // A CA that is removed, also when it comes back under another id before the pickup looks.
    let certified = Identity::certified(STRANGER + 3, &ca, &Claims::default());
    let remove = async { assert_eq!(harness.remove_ca(&alice, &ca_id).await.status, StatusCode::NO_CONTENT) };
    assert_nothing_delivered(&waiting(&harness, &certified, &pickup, remove).await);

    // Whoever is trusted still gets it.
    let approve = async { assert_eq!(harness.approve(&pickup, &alice, &proposed()).await.status, StatusCode::CREATED) };
    let answer = waiting(&harness, &WORKSPACE.identity(), &pickup, approve).await;
    assert_eq!(answer.body["status"], "approved", "{}", answer.text);
}

#[tokio::test]
async fn an_approval_that_comes_after_the_trust_is_lost_is_not_delivered() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let ca = private_key(CA);
    let signer = Identity::certified(STRANGER, &ca, &Claims::default());
    for _ in 0..5 {
        let ca_id = harness.trust(&alice, &ca, None).await;
        let pickup = harness.submit_to_collect(&proposed()).await;
        let change = async {
            assert_eq!(harness.remove_ca(&alice, &ca_id).await.status, StatusCode::NO_CONTENT);
            assert_eq!(harness.approve(&pickup, &alice, &proposed()).await.status, StatusCode::CREATED);
        };
        assert_nothing_delivered(&waiting(&harness, &signer, &pickup, change).await);
        assert_eq!(harness.collect(&pickup, 0).await.body["status"], "approved");
    }
}

// Certificate authorities.

/// What a publisher answers.
#[derive(Clone)]
enum Page {
    Key(String),
    Status(u16),
    Redirect(String),
    /// It takes the request and answers nothing for this long.
    Silent(Duration),
    /// The key, after this long.
    Late(String, Duration),
}

/// A web server on a loopback address that publishes the public key of a CA.
struct Publisher {
    url: String,
    page: Arc<Mutex<Page>>,
    hits: Arc<AtomicUsize>,
    /// The last request.
    seen: Arc<Mutex<String>>,
}

impl Publisher {
    fn start(page: Page) -> Publisher {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/ssh/public_key", listener.local_addr().unwrap());
        let publisher = Publisher { url, page: Arc::new(Mutex::new(page)), hits: Arc::default(), seen: Arc::default() };
        let (page, hits, seen) = (publisher.page.clone(), publisher.hits.clone(), publisher.seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut request = vec![0; 8192];
                let read = stream.read(&mut request).unwrap_or(0);
                *seen.lock().unwrap() = String::from_utf8_lossy(&request[..read]).into_owned();
                hits.fetch_add(1, Ordering::SeqCst);
                let page = page.lock().unwrap().clone();
                std::thread::spawn(move || {
                    let answer = |status: &str, more: &str, body: &str| {
                        format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{more}\r\n{body}", body.len())
                    };
                    let text = match page {
                        Page::Key(key) => answer("200 OK", "", &key),
                        Page::Status(status) => answer(&format!("{status} X"), "", "ssh-ed25519 AAAA"),
                        Page::Redirect(to) => answer("302 Found", &format!("location: {to}\r\n"), ""),
                        Page::Silent(time) => {
                            std::thread::sleep(time);
                            return;
                        }
                        Page::Late(key, time) => {
                            std::thread::sleep(time);
                            answer("200 OK", "", &key)
                        }
                    };
                    let _ = stream.write_all(text.as_bytes());
                });
            }
        });
        publisher
    }

    /// One that publishes the key of `ca`, as OpenBao does.
    fn of(ca: &PrivateKey) -> Publisher {
        Publisher::start(key_page(ca))
    }

    fn publish(&self, page: Page) {
        *self.page.lock().unwrap() = page;
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

fn key_page(ca: &PrivateKey) -> Page {
    Page::Key(format!("{}\n", Identity::of(ca.clone()).line()))
}

#[tokio::test]
async fn a_ca_is_trusted_by_its_key_or_by_its_url_and_listed_for_every_operator() {
    let harness = Harness::new();
    let (alice, bob) = (harness.sign_in("alice").await, harness.sign_in("bob").await);
    assert_eq!(harness.get("/api/client-cas", Some(&alice)).await.body, json!({ "client-cas": [] }));
    let (pasted, fetched) = (Identity::plain(CA), private_key(CA + 1));
    let line = format!("{} ca@example.com a comment\n", pasted.line());
    let body = json!({ "label": "  Pasted  ", "public-key": line, "allowed-principals": ["tools"] });
    let first = harness.post("/api/client-cas", &alice, body).await;
    let mut entry = json!({
        "id": first.body["id"], "label": "Pasted", "source": "pasted", "url": null, "public-key": pasted.line(),
        "fingerprint": pasted.fingerprint(), "allowed-principals": ["tools"], "last-fetched-at": null, "created-by": "alice",
        "created-at": "2026-12-16T08:00:00Z",
    });
    assert_eq!((first.status, &first.body), (StatusCode::CREATED, &entry));

    harness.advance(time::Duration::minutes(1));
    let publisher = Publisher::of(&fetched);
    let second = harness.post("/api/client-cas", &bob, json!({ "label": "Fetched", "url": publisher.url })).await;
    entry = json!({
        "id": second.body["id"], "label": "Fetched", "source": "url", "url": publisher.url, "public-key": Identity::of(fetched.clone()).line(),
        "fingerprint": Identity::of(fetched).fingerprint(), "allowed-principals": null, "last-fetched-at": "2026-12-16T08:01:00Z",
        "created-by": "bob", "created-at": "2026-12-16T08:01:00Z",
    });
    assert_eq!((second.status, &second.body), (StatusCode::CREATED, &entry));
    // One plain GET that says nothing of who asks.
    let seen = publisher.seen.lock().unwrap().to_lowercase();
    assert!(seen.starts_with("get /v1/ssh/public_key http/1.1\r\n"), "{seen}");
    for name in ["cookie", "authorization", "referer", "alice", "bob"] {
        assert!(!seen.contains(name), "{seen}");
    }
    for session in [&alice, &bob] {
        assert_eq!(harness.cas(session).await, [second.body.clone(), first.body.clone()], "the newest first");
    }

    // The same key or the same URL, however it is written, is there already.
    let exists = (StatusCode::CONFLICT, "client-ca-exists");
    let hits = publisher.hits();
    for body in [
        json!({ "label": "x", "public-key": pasted.line() }),
        json!({ "label": "x", "public-key": second.body["public-key"] }),
        json!({ "label": "x", "url": publisher.url.replace("/v1/", "/v1/./") }),
    ] {
        assert_eq!(outcome(&harness.post("/api/client-cas", &alice, body).await), exists);
    }
    assert_eq!(publisher.hits(), hits, "a URL that is there is not fetched");
    assert_eq!(outcome(&harness.remove_ca(&bob, "0123").await), (StatusCode::NOT_FOUND, "not-found"));
    let id = first.body["id"].as_str().unwrap();
    assert_eq!(harness.remove_ca(&bob, id).await.status, StatusCode::NO_CONTENT);
    assert_eq!(outcome(&harness.remove_ca(&bob, id).await), (StatusCode::NOT_FOUND, "not-found"));
    assert_eq!(harness.cas(&alice).await, [second.body]);
}

#[tokio::test]
async fn what_makes_no_ca_is_refused_by_its_field() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let line = Identity::plain(CA).line();
    let url = "https://ca.example.com/key";
    let certificate = std::fs::read_to_string(support::ssh::fixture("ed25519-cert.pub")).unwrap();
    let cases = [
        (json!({ "public-key": line }), "label"),
        (json!({ "label": "  ", "public-key": line }), "label"),
        (json!({ "label": "x".repeat(201), "public-key": line }), "label"),
        (json!({ "label": "x" }), "public-key"),
        (json!({ "label": "x", "public-key": line, "url": url }), "url"),
        (json!({ "label": "x", "public-key": null, "url": url }), "public-key"),
        (json!({ "label": "x", "public-key": "" }), "public-key"),
        (json!({ "label": "x", "public-key": format!("cert-authority {line}") }), "public-key"),
        (json!({ "label": "x", "public-key": format!("{line}\n{line}") }), "public-key"),
        (json!({ "label": "x", "public-key": certificate }), "public-key"),
        (json!({ "label": "x", "public-key": format!("{line} {}", "x".repeat(16_384)) }), "public-key"),
        (json!({ "label": "x", "url": "ca.example.com" }), "url"),
        (json!({ "label": "x", "url": "http://ca.example.com/key" }), "url"),
        (json!({ "label": "x", "url": "http://localhost.example.com/key" }), "url"),
        (json!({ "label": "x", "url": "file:///etc/ssh/ca.pub" }), "url"),
        (json!({ "label": "x", "url": "https://user:secret@ca.example.com/key" }), "url"),
        (json!({ "label": "x", "url": "https://ca.example.com/key?x" }), "url"),
        (json!({ "label": "x", "url": "https://ca.example.com/key#x" }), "url"),
        (json!({ "label": "x", "public-key": line, "allowed-principals": [] }), "allowed-principals"),
        (json!({ "label": "x", "public-key": line, "allowed-principals": null }), "allowed-principals"),
        (json!({ "label": "x", "public-key": line, "allowed-principals": ["tools", "*"] }), "allowed-principals[1]"),
        (json!({ "label": "x", "public-key": line, "allowed-principals": ["tools", "tools"] }), "allowed-principals[1]"),
        (json!({ "label": "x", "public-key": line, "note": 1 }), "note"),
    ];
    for (body, field) in cases {
        let refused = harness.post("/api/client-cas", &alice, body.clone()).await;
        assert_eq!(outcome(&refused), (StatusCode::UNPROCESSABLE_ENTITY, "invalid-request"), "{body}: {}", refused.text);
        assert_eq!(refused.body["field"], field, "{body}: {}", refused.text);
    }
    assert_eq!(harness.cas(&alice).await, Vec::<Value>::new());
    // An action without input takes `{}` and nothing else.
    let id = harness.trust(&alice, &private_key(CA), None).await;
    let extra = harness.call(Method::DELETE, &format!("/api/client-cas/{id}"), Some(&alice), Some(json!({ "x": 1 }))).await;
    assert_eq!((outcome(&extra), &extra.body["field"]), ((StatusCode::UNPROCESSABLE_ENTITY, "invalid-request"), &json!("x")));
    let refresh = harness.post(&format!("/api/client-cas/{id}/refresh"), &alice, json!({})).await;
    assert_eq!(outcome(&refresh), (StatusCode::CONFLICT, "client-ca-not-refreshable"));
}

#[tokio::test]
async fn plain_http_is_for_the_test_transport_alone_and_only_to_a_loopback_address() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let publisher = Publisher::of(&private_key(CA));
    // The service as `kynes serve` builds it.
    let sessions = kynes::server::auth::Sessions::new(key_secret(COOKIE_KEY), &PUBLIC_URL.parse().unwrap());
    let state = tempfile::tempdir().unwrap();
    let store = kynes::server::store::Store::open(state.path()).unwrap();
    let clock = harness.clock.clone();
    let service = kynes::server::Service::new(store, Arc::new(kynes::server::custody::Memory::new()), sessions)
        .with_clock(Arc::new(move || *clock.lock().unwrap()));
    let service = Arc::new(service);
    let strict = Harness { router: kynes::server::router(service.clone()), service, ..harness };
    let refused = strict.post("/api/client-cas", &alice, json!({ "label": "x", "url": publisher.url })).await;
    assert_eq!((outcome(&refused), &refused.body["field"]), ((StatusCode::UNPROCESSABLE_ENTITY, "invalid-request"), &json!("url")));
    assert_eq!(publisher.hits(), 0);
}

#[tokio::test]
async fn a_fetch_that_fails_stores_nothing_and_replaces_no_good_key() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let (ca, elsewhere) = (private_key(CA), Publisher::of(&private_key(CA + 1)));
    let line = Identity::of(ca.clone()).line();
    let bad = [
        Page::Status(404),
        Page::Status(204),
        Page::Status(500),
        Page::Redirect(elsewhere.url.clone()),
        Page::Key(String::new()),
        Page::Key("<html></html>".to_owned()),
        Page::Key(format!("{line}\n{line}\n")),
        Page::Key(format!("{line} {}", "x".repeat(16_384))),
        Page::Silent(Duration::from_millis(10)),
    ];
    let failed = (StatusCode::BAD_GATEWAY, "client-ca-fetch-failed");
    let publisher = Publisher::start(Page::Status(404));
    let body = json!({ "label": "Tools", "url": publisher.url });
    for page in &bad {
        publisher.publish(page.clone());
        let answer = harness.post("/api/client-cas", &alice, body.clone()).await;
        assert_eq!(outcome(&answer), failed, "{}", answer.text);
        assert!(!answer.text.contains("html"), "{}", answer.text);
    }
    assert_eq!(harness.cas(&alice).await, Vec::<Value>::new());

    publisher.publish(key_page(&ca));
    let added = harness.post("/api/client-cas", &alice, body).await.body;
    let refresh = format!("/api/client-cas/{}/refresh", added["id"].as_str().unwrap());
    harness.advance(time::Duration::minutes(1));
    for page in &bad {
        publisher.publish(page.clone());
        assert_eq!(outcome(&harness.post(&refresh, &alice, json!({})).await), failed);
    }
    assert_eq!(harness.cas(&alice).await, std::slice::from_ref(&added), "the last good key and its time stay");
    assert_eq!(elsewhere.hits(), 0, "a redirect is not followed");
    // One that never answers ends after five seconds.
    publisher.publish(Page::Silent(Duration::from_secs(20)));
    let started = Instant::now();
    assert_eq!(outcome(&harness.post(&refresh, &alice, json!({})).await), failed);
    assert!((4..8).contains(&started.elapsed().as_secs()), "{:?}", started.elapsed());
    // The key of another CA is not taken either.
    let other = private_key(CA + 2);
    harness.trust(&alice, &other, None).await;
    publisher.publish(key_page(&other));
    assert_eq!(outcome(&harness.post(&refresh, &alice, json!({})).await), (StatusCode::CONFLICT, "client-ca-exists"));
    assert!(harness.cas(&alice).await.contains(&added));
}

#[tokio::test]
async fn a_new_ca_key_is_fetched_when_a_certificate_needs_it_and_the_old_one_ends() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let (old, new) = (private_key(CA), private_key(CA + 1));
    let publisher = Publisher::of(&old);
    let unrelated = Publisher::of(&private_key(CA + 2));
    let add = async |label: &str, publisher: &Publisher, allowed: Value| {
        let body = json!({ "label": label, "url": publisher.url, "allowed-principals": allowed });
        harness.post("/api/client-cas", &alice, body).await.body["id"].as_str().unwrap().to_owned()
    };
    let id = add("Tools", &publisher, json!(["tools"])).await;
    add("Unrelated", &unrelated, json!(["other"])).await;
    let hits = |publisher: &Publisher| publisher.hits() - 1;
    let signed_by = |ca: &PrivateKey, claims: Claims| Identity::certified(STRANGER, ca, &claims);

    // A known signer needs no fetch, so the publisher may be away.
    publisher.publish(Page::Status(503));
    assert_eq!(outcome(&harness.templates_as(&signed_by(&old, Claims::default())).await), OK);
    assert_eq!(hits(&publisher), 0);
    // Nor does one that would be refused whoever signed it.
    let now = harness.unix();
    for claims in [
        Claims { principals: vec!["elsewhere"], ..Claims::default() },
        Claims { before: now, ..Claims::default() },
        Claims { kind: CertType::Host, ..Claims::default() },
        Claims { critical: vec!["force-command"], ..Claims::default() },
    ] {
        assert_eq!(outcome(&harness.templates_as(&signed_by(&new, claims)).await), UNAUTHORIZED);
    }
    assert_eq!((hits(&publisher), hits(&unrelated)), (0, 0));

    // The first miss tries, and the next one within a minute does not.
    let renewed = signed_by(&new, Claims::default());
    assert_eq!(outcome(&harness.templates_as(&renewed).await), UNAUTHORIZED);
    publisher.publish(key_page(&new));
    assert_eq!(outcome(&harness.templates_as(&renewed).await), UNAUTHORIZED);
    assert_eq!(hits(&publisher), 1);
    // An operator does not have to wait for that.
    let pickup = harness.submit_to_collect(&proposed()).await;
    let refresh = async {
        let refreshed = harness.post(&format!("/api/client-cas/{id}/refresh"), &alice, json!({})).await;
        assert_eq!((refreshed.status, &refreshed.body["public-key"]), (StatusCode::OK, &json!(Identity::of(new.clone()).line())));
        assert_eq!(refreshed.body["id"], json!(id));
    };
    // It also ends the wait of a pickup that the old key vouches for.
    assert_nothing_delivered(&waiting(&harness, &signed_by(&old, Claims::default()), &pickup, refresh).await);
    assert_eq!(outcome(&harness.templates_as(&renewed).await), OK);
    assert_eq!(outcome(&harness.templates_as(&signed_by(&old, Claims::default())).await), UNAUTHORIZED);

    // After a minute a miss fetches again, once for however many calls need it.
    let newest = private_key(CA + 3);
    publisher.publish(Page::Late(Identity::of(newest.clone()).line(), Duration::from_millis(300)));
    harness.advance(time::Duration::minutes(1));
    let before = hits(&publisher);
    let renewed = signed_by(&newest, Claims::default());
    let answers = tokio::join!(harness.templates_as(&renewed), harness.templates_as(&renewed), harness.templates_as(&renewed));
    assert_eq!([outcome(&answers.0), outcome(&answers.1), outcome(&answers.2)], [OK, OK, OK]);
    assert_eq!((hits(&publisher) - before, hits(&unrelated)), (1, 0), "another CA may not name `tools`");
}

#[tokio::test]
async fn a_new_ca_key_that_cannot_be_stored_is_no_refusal_until_it_is() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let (old, new) = (private_key(CA), private_key(CA + 1));
    let publisher = Publisher::of(&old);
    let added = harness.post("/api/client-cas", &alice, json!({ "label": "Tools", "url": publisher.url })).await;
    let refresh = format!("/api/client-cas/{}/refresh", added.body["id"].as_str().unwrap());
    publisher.publish(key_page(&new));
    let connection = rusqlite::Connection::open(harness.state_dir.path().join(FILE_NAME)).unwrap();
    connection.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON client_cas BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    let signed_by = |ca: &PrivateKey| Identity::certified(STRANGER, ca, &Claims::default());
    let failed = (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable");
    // Also when it is tried again within the minute that no other fetch begins in, as the command line does after a 503.
    for _ in 0..2 {
        assert_eq!(outcome(&harness.templates_as(&signed_by(&new)).await), failed);
    }
    assert_eq!(publisher.hits(), 2, "the first fetch and one more");
    assert_eq!(outcome(&harness.templates_as(&signed_by(&old)).await), OK, "a known signer needs no write");
    assert_eq!(outcome(&harness.post(&refresh, &alice, json!({})).await), failed);

    connection.execute_batch("DROP TRIGGER fail").unwrap();
    assert_eq!(harness.post(&refresh, &alice, json!({})).await.status, StatusCode::OK);
    assert_eq!(outcome(&harness.templates_as(&signed_by(&new)).await), OK);
    assert_eq!(outcome(&harness.templates_as(&signed_by(&old)).await), UNAUTHORIZED, "once it is stored, an unknown signer is refused");
}

#[tokio::test]
async fn a_failed_refresh_of_a_ca_that_is_removed_meanwhile_finds_none() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let publisher = Publisher::of(&private_key(CA));
    let added = harness.post("/api/client-cas", &alice, json!({ "label": "Tools", "url": publisher.url })).await;
    let id = added.body["id"].as_str().unwrap();
    publisher.publish(Page::Late("no key".to_owned(), Duration::from_millis(500)));
    let remove = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(harness.remove_ca(&alice, id).await.status, StatusCode::NO_CONTENT);
    };
    let uri = format!("/api/client-cas/{id}/refresh");
    let (refreshed, ()) = tokio::join!(harness.post(&uri, &alice, json!({})), remove);
    assert_eq!(outcome(&refreshed), (StatusCode::NOT_FOUND, "not-found"));
    assert_eq!(publisher.hits(), 2, "the removal came during the fetch");
}

#[tokio::test]
async fn a_ca_that_is_removed_while_its_key_is_fetched_stays_removed() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let (old, new) = (private_key(CA), private_key(CA + 1));
    let publisher = Publisher::of(&old);
    let added = harness.post("/api/client-cas", &alice, json!({ "label": "Tools", "url": publisher.url })).await;
    let id = added.body["id"].as_str().unwrap();
    publisher.publish(Page::Late(Identity::of(new.clone()).line(), Duration::from_millis(500)));
    let remove = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(harness.remove_ca(&alice, id).await.status, StatusCode::NO_CONTENT);
    };
    let uri = format!("/api/client-cas/{id}/refresh");
    let signer = Identity::certified(STRANGER, &new, &Claims::default());
    let (refreshed, call, ()) = tokio::join!(harness.post(&uri, &alice, json!({})), harness.templates_as(&signer), remove);
    assert_eq!(outcome(&refreshed), (StatusCode::NOT_FOUND, "not-found"));
    assert_eq!(outcome(&call), UNAUTHORIZED);
    assert_eq!(publisher.hits(), 2, "the call joined the fetch that was under way");
    assert_eq!(harness.cas(&alice).await, Vec::<Value>::new());
}

// The upgrade.

#[tokio::test]
async fn a_database_of_0_2_0_goes_on_and_a_new_key_collects_what_was_asked_for_before() {
    let state_dir = tempfile::tempdir().unwrap();
    let connection = rusqlite::Connection::open(state_dir.path().join(FILE_NAME)).unwrap();
    connection.execute_batch(include_str!("fixtures/kynes-0.2.0.sql")).unwrap();
    drop(connection);
    let harness = Harness::open(state_dir);
    // The fixture was written after the time that the harness starts at.
    harness.advance(time::Duration::days(20));
    let alice = harness.sign_in("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let key = Identity::plain(STRANGER);
    harness.approved(&bob, &key, "upgraded").await;
    let collect = async |name: &str| {
        let pickup = Pickup { secret: format!("the pickup secret of the {name} request") };
        harness.signed_call(Method::POST, &pickup.uri(), Some(&key), Some(json!({ "pickup-secret": pickup.secret }))).await.body
    };
    for (name, status) in
        [("pending", "pending"), ("denied", "denied"), ("approved", "approved"), ("voucher", "approved"), ("presented", "approved")]
    {
        assert_eq!(collect(name).await["status"], status, "{name}");
    }
    let requests = harness.get("/api/requests?state=all", Some(&alice)).await.body["requests"].as_array().unwrap().clone();
    assert_eq!((requests.len(), requests.iter().all(|request| request["client"] == "development")), (5, true), "{requests:?}");
    let tokens = harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().clone();
    assert_eq!((tokens.len(), tokens.iter().filter(|token| token["state"] == "revoked").count()), (3, 1), "{tokens:?}");
    let templates = harness.templates_as(&key).await.body;
    assert_eq!((&templates[0]["name"], &templates[0]["revision"]), (&json!("release"), &json!(2)));
    let voucher = harness.get("/api/vouchers", Some(&alice)).await.body["vouchers"][0].clone();
    assert_eq!((&voucher["tokens-used"], &voucher["limits"]["max-tokens"]), (&json!(1), &json!(2)), "{voucher}");

    // The pending request is approved, and what it yields is collected.
    let pending = requests.iter().find(|request| request["status"] == "pending").unwrap();
    let uri = format!("/api/requests/{}/approve", pending["id"].as_str().unwrap());
    assert_eq!(harness.post(&uri, &bob, pending["requested"].clone()).await.status, StatusCode::CREATED);
    assert!(collect("pending").await["token"].as_str().unwrap().starts_with("kynes.bob."));
}
