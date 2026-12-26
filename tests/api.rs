//! The HTTP interface through its router, with keys in memory, held to `docs/specifications/http-api.openapi.yml`: every exchange a test makes is checked against the document's route, status and schemas.

#[path = "support/harness.rs"]
mod harness;
mod support;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use harness::*;
use kynes::config::KeyCustody;
use kynes::config::secret::{Secret, SecretSource};
use kynes::config::vault::{VaultAddress, VaultAuth, VaultConnection};
use kynes::server::auth::Sessions;
use kynes::server::auth::clients::Clients;
use kynes::server::custody::{BoxFuture, Custody, CustodyError, Memory, OpenBao, SignError, Signed, ToSign};
use kynes::server::store::{FILE_NAME, Store};
use kynes::server::{Clock, Service, api, router};
use kynes::token::{self, Context, PublicKey, Reason};
use reqwest::Url;
use serde_json::{Value, json};
use support::OpenApi;
use tempfile::TempDir;
use time::OffsetDateTime;
use time::macros::datetime;
use tower::ServiceExt;

// The routes.

#[tokio::test]
async fn the_service_serves_the_routes_of_the_openapi_document() {
    let harness = Harness::new();
    let documented: BTreeSet<String> = harness.openapi.endpoints();
    let served: BTreeSet<String> = api::endpoints().iter().map(|(method, path)| format!("{method} {path}")).collect();
    assert_eq!(served, documented);

    // Each one answers on its route rather than as an unknown path or method.
    let session = harness.sign_in("alice").await;
    for endpoint in &served {
        let (method, path) = endpoint.split_once(' ').unwrap();
        let uri = path.replace("{operator}", "alice").replace("{id}", "0123456789abcdef0123456789abcdef");
        let answer = if uri.starts_with("/api/agent/") {
            harness.agent_call(method.parse().unwrap(), &uri, Some(&basic(WORKSPACE)), None).await
        } else {
            harness.call(method.parse().unwrap(), &uri, Some(&session), None).await
        };
        assert_ne!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{endpoint}");
        assert!(!answer.text.contains("no such endpoint"), "{endpoint}: {}", answer.text);
    }
}

#[tokio::test]
async fn an_unknown_path_or_method_is_answered_with_an_error_body() {
    let harness = Harness::new();
    let session = harness.sign_in("alice").await;
    let unknown = harness.get("/api/nothing/here", Some(&session)).await;
    assert_eq!((unknown.status, unknown.code()), (StatusCode::NOT_FOUND, "not-found"));
    let unknown = harness.agent_call(Method::GET, "/api/agent/nothing/here", Some(&basic(WORKSPACE)), None).await;
    assert_eq!((unknown.status, unknown.code()), (StatusCode::NOT_FOUND, "not-found"));
    for path in harness.openapi.path_templates() {
        let uri = path.replace("{operator}", "alice").replace("{id}", "x");
        for method in [Method::GET, Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
            if harness.openapi.endpoints().contains(&format!("{method} {path}")) {
                continue;
            }
            let answer = if uri.starts_with("/api/agent/") {
                harness.agent_call(method.clone(), &uri, Some(&basic(WORKSPACE)), None).await
            } else {
                harness.call(method.clone(), &uri, Some(&session), None).await
            };
            assert_eq!((answer.status, answer.code()), (StatusCode::METHOD_NOT_ALLOWED, "method-not-allowed"), "{method} {uri}");
        }
    }
}

#[tokio::test]
async fn a_path_parameter_that_cannot_be_decoded_is_answered_400() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    for (method, uri) in
        [(Method::GET, "/api/public/operators/%FF"), (Method::GET, "/api/tokens/%FF"), (Method::POST, "/api/tokens/%FF/revoke")]
    {
        let answer = harness.call(method, uri, Some(&alice), None).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::BAD_REQUEST, "bad-request"), "{uri}: {}", answer.text);
    }
}

#[tokio::test]
async fn health_reports_the_service_is_up() {
    let answer = Harness::new().get("/healthz", None).await;
    assert_eq!((answer.status, answer.body), (StatusCode::OK, json!({ "status": "ok" })));
}

// The validation criteria.

#[tokio::test]
async fn every_public_endpoint_answers_without_a_session_and_holds_no_private_key_token_or_label() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let created = harness.post("/api/tokens", &alice, release_night("2026-12-17T08:00:00Z")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let revoked =
        harness.call(Method::POST, &format!("/api/tokens/{}/revoke", created.body["id"].as_str().unwrap()), Some(&alice), None).await;
    assert_eq!(revoked.status, StatusCode::OK);

    let private = harness.custody.private_key("alice").unwrap();
    let secrets = [private.to_bytes_hex(), created.body["token"].as_str().unwrap().to_owned(), "Kynes release night".to_owned()];
    let endpoints = harness.openapi.endpoints();
    let public: Vec<&String> =
        endpoints.iter().filter(|endpoint| endpoint.contains("/api/public/") || endpoint.ends_with("/healthz")).collect();
    assert_eq!(public.len(), 4, "{public:?}");
    for endpoint in public {
        let (method, path) = endpoint.split_once(' ').unwrap();
        let path = path.replace("{operator}", "alice");
        assert_eq!(method, "GET", "no public endpoint takes anything");
        let answer = harness.get(&path, None).await;
        assert_eq!(answer.status, StatusCode::OK, "{endpoint}: {}", answer.text);
        let headers = format!("{:?}", answer.headers);
        for secret in &secrets {
            assert!(
                !answer.text.contains(secret.as_str()) && !headers.contains(secret.as_str()),
                "{endpoint} holds {secret}: {}",
                answer.text
            );
        }
    }
}

#[tokio::test]
async fn neither_of_two_operators_can_read_list_or_revoke_the_other_s_tokens() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let alices = harness.post("/api/tokens", &alice, release_night("2026-12-17T08:00:00Z")).await;
    let bobs = harness.post("/api/tokens", &bob, json!({ "label": "Bob's", "subject": { "kind": "other", "id": "x" } })).await;
    let (alices, bobs) = (alices.body["id"].as_str().unwrap().to_owned(), bobs.body["id"].as_str().unwrap().to_owned());

    for (session, own, other) in [(&alice, &alices, &bobs), (&bob, &bobs, &alices)] {
        for query in ["", "?state=all"] {
            let listed = harness.get(&format!("/api/tokens{query}"), Some(session)).await;
            let ids: Vec<&str> = listed.body["tokens"].as_array().unwrap().iter().map(|entry| entry["id"].as_str().unwrap()).collect();
            assert_eq!(ids, [own.as_str()]);
        }
        let read = harness.get(&format!("/api/tokens/{other}"), Some(session)).await;
        assert_eq!((read.status, read.code()), (StatusCode::NOT_FOUND, "not-found"));
        let revoke = harness.call(Method::POST, &format!("/api/tokens/{other}/revoke"), Some(session), None).await;
        assert_eq!((revoke.status, revoke.code()), (StatusCode::NOT_FOUND, "not-found"));
    }
    for (session, id) in [(&alice, &alices), (&bob, &bobs)] {
        assert_eq!(
            harness.get(&format!("/api/tokens/{id}"), Some(session)).await.body["state"],
            "live",
            "the other's attempt changed nothing"
        );
    }
    assert_eq!(harness.get("/api/public/revocations", None).await.body, json!({ "revoked": [] }));
}

// Sessions and changing requests.

#[tokio::test]
async fn every_session_endpoint_answers_401_without_a_valid_session() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let other_key = Sessions::new(key_secret("another cookie key, also at least 32 bytes"), &Url::parse(PUBLIC_URL).unwrap());
    let forged = other_key.start("alice", harness.now()).await.unwrap();
    let forged = Session { operator: "alice".to_owned(), cookie: forged.to_str().unwrap().split(';').next().unwrap().to_owned() };
    let endpoints = harness.openapi.session_endpoints();
    assert_eq!(endpoints.len(), 24, "{endpoints:?}");
    harness.advance(time::Duration::hours(12));
    for session in [None, Some(&forged), Some(&alice)] {
        for endpoint in &endpoints {
            let (method, path) = endpoint.split_once(' ').unwrap();
            let uri = path.replace("{id}", "x");
            let answer = harness.call(method.parse().unwrap(), &uri, session, None).await;
            assert_eq!((answer.status, answer.code()), (StatusCode::UNAUTHORIZED, "signed-out"), "{endpoint}");
        }
    }
}

#[tokio::test]
async fn a_session_lasts_twelve_hours() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    harness.advance(time::Duration::hours(12) - time::Duration::seconds(1));
    let me = harness.get("/api/me", Some(&alice)).await;
    assert_eq!(me.body, json!({ "operator": "alice", "has-keypair": false, "public-key": null }));
}

#[tokio::test]
async fn a_changing_request_is_accepted_only_from_the_service_s_origin_with_a_json_body() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let request = |origin: Option<&str>, content_type: Option<&str>| {
        let mut builder = Request::post("/api/key").header(header::COOKIE, &alice.cookie);
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        if let Some(content_type) = content_type {
            builder = builder.header(header::CONTENT_TYPE, content_type);
        }
        builder.body(Body::empty()).unwrap()
    };
    for origin in [None, Some("https://elsewhere.example.com"), Some("http://kynes.example.com")] {
        let answer = harness.send(request(origin, Some("application/json")), None).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::FORBIDDEN, "cross-origin"), "{origin:?}");
    }
    for content_type in [None, Some("application/x-www-form-urlencoded"), Some("text/plain")] {
        let answer = harness.send(request(Some(PUBLIC_URL), content_type), None).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::UNSUPPORTED_MEDIA_TYPE, "not-json"), "{content_type:?}");
    }
    let answer = harness.send(request(Some(PUBLIC_URL), Some("application/json")), None).await;
    assert_eq!((answer.status, answer.code()), (StatusCode::PRECONDITION_FAILED, "operator-changed"));
    assert_eq!(answer.body["message"], "This page is out of date or was opened for another operator. Reload the page to continue.");
    assert_eq!(harness.get("/api/public/operators", None).await.body, json!({ "operators": [] }), "nothing was created");
    let mut named = request(Some(PUBLIC_URL), Some("application/json"));
    named.headers_mut().insert("kynes-operator", alice.operator.parse().unwrap());
    let answer = harness.send(named, None).await;
    assert_eq!(answer.status, StatusCode::CREATED);
}

#[tokio::test]
async fn every_session_change_requires_exactly_one_header_naming_its_operator() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let before = harness.database_text();
    for (method, path) in api::endpoints() {
        if method.is_safe() || !path.starts_with("/api/") || path.starts_with("/api/public/") || path.starts_with("/api/agent/") {
            continue;
        }
        assert!(harness.openapi.has_parameter(method.as_str(), path, "PageOperator"), "{method} {path} must declare PageOperator");
        for operators in [&[][..], &[""][..], &["bob"][..], &["alice", "alice"][..]] {
            let mut request = Request::builder()
                .method(method.clone())
                .uri(path.replace("{id}", "x"))
                .header(header::COOKIE, &alice.cookie)
                .header(header::ORIGIN, PUBLIC_URL)
                .header(header::CONTENT_TYPE, "application/json");
            for operator in operators {
                request = request.header("kynes-operator", *operator);
            }
            // The refusal comes before body parsing or a lookup in the handler.
            let answer = harness.send(request.body(Body::from("{")).unwrap(), None).await;
            assert_eq!(
                (answer.status, answer.code()),
                (StatusCode::PRECONDITION_FAILED, "operator-changed"),
                "{method} {path}, {operators:?}"
            );
        }
    }
    assert_eq!(harness.database_text(), before);
}

#[tokio::test]
async fn a_stale_page_cannot_sign_save_a_template_or_cancel_a_voucher() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let stale = Session { operator: "bob".to_owned(), cookie: alice.cookie.clone() };
    let voucher = harness.post("/api/vouchers", &alice, json!({ "label": "Release", "limits": { "max-tokens": 1 } })).await;
    assert_eq!(voucher.status, StatusCode::CREATED);
    let id = voucher.body["voucher"]["id"].as_str().unwrap();
    let cancel = format!("/api/vouchers/{id}/cancel");
    let changes = [
        ("/api/tokens", release_night("2026-12-17T08:00:00Z"), StatusCode::CREATED),
        ("/api/templates", json!({ "scope": "team", "name": "release", "label": "Release" }), StatusCode::CREATED),
        (cancel.as_str(), json!({}), StatusCode::OK),
    ];
    for (path, body, status) in changes {
        let before = harness.database_text();
        let refused = harness.post(path, &stale, body.clone()).await;
        assert_eq!((refused.status, refused.code()), (StatusCode::PRECONDITION_FAILED, "operator-changed"), "{path}");
        assert_eq!(harness.database_text(), before, "{path} changed the database");

        // The same body reaches a real write when the page names the operator in the cookie.
        let accepted = harness.post(path, &alice, body).await;
        assert_eq!(accepted.status, status, "{path}: {}", accepted.text);
        assert_ne!(harness.database_text(), before, "{path} did not exercise a write");
    }
}

#[tokio::test]
async fn previews_require_the_page_operator_and_use_that_operator() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let stale = Session { operator: "bob".to_owned(), cookie: alice.cookie.clone() };
    let previews = [
        ("/api/tokens/preview", release_night("2026-12-17T08:00:00Z")),
        ("/api/vouchers/preview", json!({ "label": "Release", "limits": { "max-tokens": 1 } })),
    ];
    for (path, proposed) in previews {
        let refused = harness.post(path, &stale, proposed.clone()).await;
        assert_eq!((refused.status, refused.code()), (StatusCode::PRECONDITION_FAILED, "operator-changed"), "{path}");
        let answer = harness.post(path, &alice, proposed).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text);
        assert!(answer.body["datalog"].as_str().unwrap().contains("issuer(\"alice\")"), "{path}");
    }
}

// Clients' credentials.

#[tokio::test]
async fn every_agent_endpoint_answers_401_without_a_client_s_credentials_and_stores_nothing() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let endpoints = harness.openapi.agent_endpoints();
    let served = api::endpoints().iter().filter(|(_, path)| path.starts_with("/api/agent/")).count();
    assert_eq!((endpoints.len(), served), (3, 3), "{endpoints:?}");

    let (name, secret) = WORKSPACE;
    let refused = [
        None,
        Some("".to_owned()),
        Some("Basic".to_owned()),
        Some("Basic not-base64!".to_owned()),
        Some(format!("Basic {}", STANDARD.encode(format!("{name}{secret}")))),
        Some(format!("Bearer {}", STANDARD.encode(format!("{name}:{secret}")))),
        Some(basic((name, ""))),
        Some(basic(("", secret))),
        Some(basic(("unknown", secret))),
        Some(basic(("unknown", OTHER.1))),
        Some(basic(("Workspace", secret))),
        Some(basic((name, "a-wrong-secret-that-has-at-least-32-characters"))),
        Some(basic((name, &secret[..secret.len() - 1]))),
        Some(basic((name, &format!("{secret} ")))),
        Some(basic((name, OTHER.1))),
    ];
    let mut bodies = BTreeSet::new();
    // Paths and methods that do not exist are refused in the same way, so the answer says nothing about what does.
    let unknown = ["GET /api/agent/requests", "DELETE /api/agent/requests", "GET /api/agent/nothing", "GET /api/agent/requests/x/pickup"];
    for endpoint in endpoints.iter().map(String::as_str).chain(unknown) {
        let (method, uri) = endpoint.split_once(' ').unwrap();
        let uri = &uri.replace("{id}", "0123456789abcdef0123456789abcdef");
        for authorization in &refused {
            let body = (method == "POST").then(|| submission(&release_night("2026-12-17T08:00:00Z")));
            let answer = harness.agent_call(method.parse().unwrap(), uri, authorization.as_deref(), body).await;
            assert_eq!((answer.status, answer.code()), (StatusCode::UNAUTHORIZED, "client-unauthorized"), "{endpoint} {authorization:?}");
            assert!(answer.headers[header::WWW_AUTHENTICATE].to_str().unwrap().starts_with("Basic "), "{:?}", answer.headers);
            bodies.insert(answer.text);
        }
        // A session is no credential, even from the service's own origin.
        let answer = harness.call(method.parse().unwrap(), uri, Some(&alice), None).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::UNAUTHORIZED, "client-unauthorized"), "{endpoint} with a session");
        bodies.insert(answer.text);
    }
    assert_eq!(bodies.len(), 1, "every refusal reads the same: {bodies:?}");

    // The credentials are checked before anything else about the request.
    let oversized = Request::post("/api/agent/requests").header(header::CONTENT_TYPE, "text/plain").body(Body::from(vec![b' '; 70_000]));
    assert_eq!(harness.send(oversized.unwrap(), None).await.code(), "client-unauthorized");

    assert_eq!(harness.get("/api/requests?state=all", Some(&alice)).await.body, json!({ "requests": [] }), "nothing was stored");
    let accepted = harness.submit(&release_night("2026-12-17T08:00:00Z")).await;
    assert_eq!(accepted.status, StatusCode::CREATED, "{}", accepted.text);
}

#[tokio::test]
async fn a_service_with_no_clients_accepts_no_agent() {
    let state_dir = tempfile::tempdir().unwrap();
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let app = router(Arc::new(Service::new(Store::open(state_dir.path()).unwrap(), Arc::new(Memory::new()), sessions)));
    let request = Request::post("/api/agent/requests").header(header::AUTHORIZATION, basic(WORKSPACE)).body(Body::empty()).unwrap();
    assert_eq!(app.oneshot(request).await.unwrap().status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn no_credentials_of_a_client_open_a_session_endpoint() {
    let harness = Harness::new();
    for endpoint in harness.openapi.session_endpoints() {
        let (method, path) = endpoint.split_once(' ').unwrap();
        let request = Request::builder()
            .method(method)
            .uri(path.replace("{id}", "x"))
            .header(header::AUTHORIZATION, basic(WORKSPACE))
            .header(header::ORIGIN, PUBLIC_URL)
            .header(header::CONTENT_TYPE, "application/json");
        let answer = harness.send(request.body(Body::empty()).unwrap(), None).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::UNAUTHORIZED, "signed-out"), "{endpoint}");
    }
}

#[tokio::test]
async fn a_client_s_secret_is_read_for_each_request_and_one_that_cannot_be_read_is_answered_503() {
    let secrets = tempfile::tempdir().unwrap();
    let path = |name: &str| secrets.path().join(name);
    let file = |name: &str| (name.to_owned(), Secret { source: SecretSource::File(path(name)), dir: Default::default() });
    let mut harness = Harness::new();
    let state_dir = tempfile::tempdir().unwrap();
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let service = Service::new(Store::open(state_dir.path()).unwrap(), Arc::new(Memory::new()), sessions)
        .with_clients(Clients::new([file("workspace"), file("other")].into()));
    harness.router = router(Arc::new(service));
    std::fs::write(path("workspace"), format!("{}\n", WORKSPACE.1)).unwrap();
    std::fs::write(path("other"), OTHER.1).unwrap();
    let proposed = json!({ "label": "x", "subject": { "kind": "other", "id": "x" } });
    let submit = |client| {
        let authorization = basic(client);
        let (harness, body) = (&harness, submission(&proposed));
        async move { harness.agent_call(Method::POST, "/api/agent/requests", Some(&authorization), Some(body)).await }
    };
    assert_eq!(submit(WORKSPACE).await.status, StatusCode::CREATED);

    // A new secret works at once, the old one no longer does, and the other client is not affected.
    let renewed = ("workspace", "the-renewed-client-secret-of-at-least-32-characters");
    std::fs::write(path("workspace"), renewed.1).unwrap();
    assert_eq!(submit(WORKSPACE).await.code(), "client-unauthorized");
    assert_eq!(submit(renewed).await.status, StatusCode::CREATED);
    assert_eq!(submit(OTHER).await.status, StatusCode::CREATED);

    // One that is too short, or gone, accepts nothing and says so without saying where it is kept.
    std::fs::write(path("workspace"), "short").unwrap();
    let short = submit(("workspace", "short")).await;
    std::fs::remove_file(path("workspace")).unwrap();
    let gone = submit(renewed).await;
    for answer in [short, gone] {
        assert_eq!((answer.status, answer.code()), (StatusCode::SERVICE_UNAVAILABLE, "client-secret-unavailable"), "{}", answer.text);
        assert!(!answer.text.contains(&*secrets.path().to_string_lossy()), "{}", answer.text);
    }
    assert_eq!(submit(OTHER).await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn each_request_has_the_name_of_its_client_and_no_stored_record_has_a_secret() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let mut ids = Vec::new();
    for client in [WORKSPACE, OTHER] {
        let answer = harness.agent_call(Method::POST, "/api/agent/requests", Some(&basic(client)), Some(submission(&proposed))).await;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        ids.push((answer.body["id"].as_str().unwrap().to_owned(), client.0));
    }
    for (id, client) in &ids {
        assert_eq!(harness.get(&format!("/api/requests/{id}"), Some(&alice)).await.body["client"], *client);
    }
    let denied = harness.call(Method::POST, &format!("/api/requests/{}/deny", ids[1].0), Some(&alice), None).await;
    assert_eq!(denied.body["client"], "other");
    let rows = harness.database_text();
    assert!(rows.contains("workspace"), "the database holds the name, so the search reads it");
    for (_, secret) in [WORKSPACE, OTHER] {
        assert!(!rows.contains(secret) && !rows.contains(&STANDARD.encode(secret)), "{rows}");
    }
}

// The keypair.

#[tokio::test]
async fn an_operator_creates_one_keypair_and_anyone_reads_its_public_key() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    assert_eq!(harness.get("/api/public/operators/alice", None).await.status, StatusCode::NOT_FOUND);

    let created = harness.call(Method::POST, "/api/key", Some(&alice), Some(json!({}))).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let key = created.body["public-key"].as_str().unwrap().to_owned();
    assert_eq!(created.body, json!({ "operator": "alice", "public-key": key }));
    assert_eq!(public_key(&key), harness.custody.private_key("alice").unwrap().public());

    let again = harness.call(Method::POST, "/api/key", Some(&alice), None).await;
    assert_eq!((again.status, again.code()), (StatusCode::CONFLICT, "keypair-exists"));
    assert_eq!(harness.get("/api/me", Some(&alice)).await.body, json!({ "operator": "alice", "has-keypair": true, "public-key": key }));
    assert_eq!(harness.get("/api/public/operators/alice", None).await.body, json!({ "operator": "alice", "public-key": key }));

    harness.operator_with_keypair("aaron").await;
    let listed = harness.get("/api/public/operators", None).await;
    let handles: Vec<&str> =
        listed.body["operators"].as_array().unwrap().iter().map(|operator| operator["operator"].as_str().unwrap()).collect();
    assert_eq!(handles, ["aaron", "alice"]);
}

#[tokio::test]
async fn a_token_cannot_be_signed_without_a_keypair() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let answer = harness.post("/api/tokens", &alice, release_night("2026-12-17T08:00:00Z")).await;
    assert_eq!((answer.status, answer.code()), (StatusCode::CONFLICT, "no-keypair"));
}

// Tokens.

#[tokio::test]
async fn a_signed_token_verifies_with_the_published_key_and_revoking_it_puts_it_on_the_revoked_list() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let created = harness.post("/api/tokens", &alice, release_night("2026-12-17T08:00:00Z")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let entry = &created.body;
    assert_eq!(entry["state"], "live");
    assert_eq!(entry["issued-at"], "2026-12-16T08:00:00Z");
    assert_eq!(entry["expires-at"], "2026-12-17T08:00:00Z");
    assert_eq!(entry["revoked-at"], Value::Null);
    assert_eq!(entry["operator-choice"], json!({ "delegable": true }));
    assert_eq!(entry["grants"], release_night("")["grants"]);
    assert_eq!(entry["directives"], json!(["Do not merge until CI is green"]));
    let text = entry["token"].as_str().unwrap().to_owned();
    assert!(text.starts_with("kynes.alice."), "{text}");

    let published = harness.get("/api/public/operators/alice", None).await;
    let keys = HashMap::from([("alice".to_owned(), public_key(published.body["public-key"].as_str().unwrap()))]);
    let verify = |revoked: &Value| {
        let revoked: HashSet<String> = revoked["revoked"].as_array().unwrap().iter().map(|id| id.as_str().unwrap().to_owned()).collect();
        let context = Context {
            now: harness.now(),
            keys: &keys,
            revoked: Some(revoked),
            holder: Some(vec!["t3-thread:lead-thread".parse().unwrap()]),
            asked: vec!["release=wyrd-company/kynes".parse().unwrap()],
        };
        token::verify(&text, &context)
    };
    let verification = verify(&harness.get("/api/public/revocations", None).await.body);
    assert!(verification.valid, "{verification:?}");
    assert_eq!(verification.label.as_deref(), Some("Kynes release night"));
    assert!(verification.asked[0].held);
    assert_eq!(verification.grants.len(), 3, "the operator choice, merge and release");

    harness.advance(time::Duration::minutes(5));
    let id = entry["id"].as_str().unwrap();
    let revoked = harness.call(Method::POST, &format!("/api/tokens/{id}/revoke"), Some(&alice), None).await;
    assert_eq!(revoked.status, StatusCode::OK);
    assert_eq!((revoked.body["state"].as_str(), revoked.body["revoked-at"].as_str()), (Some("revoked"), Some("2026-12-16T08:05:00Z")));
    let list = harness.get("/api/public/revocations", None).await.body;
    assert_eq!(list["revoked"].as_array().unwrap().len(), 1);
    assert_eq!(verify(&list).reason, Some(Reason::Revoked));

    let again = harness.call(Method::POST, &format!("/api/tokens/{id}/revoke"), Some(&alice), Some(json!({}))).await;
    assert_eq!(again.status, StatusCode::OK, "revoking twice is not an error");
    assert_eq!(again.body["revoked-at"], "2026-12-16T08:05:00Z");
    assert_eq!(harness.get("/api/public/revocations", None).await.body, list);

    harness.advance(time::Duration::days(1));
    assert_eq!(harness.get("/api/public/revocations", None).await.body, json!({ "revoked": [] }), "dropped once it has expired");
}

#[tokio::test]
async fn the_list_holds_live_tokens_unless_all_are_asked_for() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let mut ids = Vec::new();
    for (label, expires) in [("open", Value::Null), ("ends", json!("2026-12-16T09:00:00Z")), ("gone", Value::Null)] {
        let created = harness
            .post("/api/tokens", &alice, json!({ "label": label, "subject": { "kind": "other", "id": "x" }, "expires-at": expires }))
            .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
        ids.push(created.body["id"].as_str().unwrap().to_owned());
        harness.advance(time::Duration::seconds(1));
    }
    harness.call(Method::POST, &format!("/api/tokens/{}/revoke", ids[2]), Some(&alice), None).await;
    let labels = |answer: Answer| -> Vec<(String, String)> {
        answer.body["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry["label"].as_str().unwrap().to_owned(), entry["state"].as_str().unwrap().to_owned()))
            .collect()
    };
    let pairs = |items: &[(&str, &str)]| items.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    assert_eq!(labels(harness.get("/api/tokens", Some(&alice)).await), pairs(&[("ends", "live"), ("open", "live")]));
    harness.advance(time::Duration::hours(1));
    assert_eq!(labels(harness.get("/api/tokens?state=live", Some(&alice)).await), pairs(&[("open", "live")]));
    assert_eq!(
        labels(harness.get("/api/tokens?state=all", Some(&alice)).await),
        pairs(&[("gone", "revoked"), ("ends", "expired"), ("open", "live")])
    );
    let bad = harness.get("/api/tokens?state=some", Some(&alice)).await;
    assert_eq!((bad.status, bad.code()), (StatusCode::BAD_REQUEST, "bad-request"));
}

#[tokio::test]
async fn a_token_request_that_does_not_conform_is_answered_422_with_the_field() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let base = json!({ "label": "A label", "subject": { "kind": "other", "id": "x" } });
    let with = |key: &str, value: Value| {
        let mut request = base.clone();
        request[key] = value;
        request
    };
    let grant = |name: &str, value: &str| json!({ "name": name, "value": value, "delegable": false });
    let mut both = with("expires-at", json!("2026-12-17T08:00:00Z"));
    both["lifetime-seconds"] = json!(3600);
    let cases = [
        (with("label", json!("")), "label"),
        (with("label", json!("x".repeat(201))), "label"),
        (with("subject", json!({ "kind": "robot", "id": "x" })), "subject.kind"),
        (with("subject", json!({ "kind": "other", "id": "" })), "subject.id"),
        (with("subject", json!({ "kind": "dagu-run", "id": "no-run-id" })), "subject.id"),
        (with("grants", json!([grant("operator", "alice")])), "grants[0]"),
        (with("grants", json!([grant("merge", "a"), grant("merge", "a")])), "grants[1]"),
        (with("grants", json!([grant("Merge", "a")])), "grants[0].name"),
        (with("grants", json!([grant("merge", "")])), "grants[0].value"),
        (with("directives", json!(["fine", ""])), "directives[1]"),
        (with("expires-at", json!("2026-12-16T08:00:00Z")), "expires-at"),
        (with("expires-at", json!("tomorrow")), "expires-at"),
        (with("expires-at", json!("9999-12-31T23:59:59-01:00")), "expires-at"),
        (with("lifetime-seconds", json!(0)), "lifetime-seconds"),
        (with("lifetime-seconds", json!(-3600)), "lifetime-seconds"),
        (with("lifetime-seconds", json!(1.5)), "lifetime-seconds"),
        (with("lifetime-seconds", json!("8h")), "lifetime-seconds"),
        (with("lifetime-seconds", json!(300_000_000_000_i64)), "lifetime-seconds"),
        (both, "lifetime-seconds"),
        (with("grants", json!([{ "name": "merge", "value": "a" }])), "grants[0].delegable"),
        (with("colour", json!("red")), "colour"),
        (json!({ "subject": { "kind": "other", "id": "x" } }), "label"),
    ];
    for (request, field) in cases {
        for path in ["/api/tokens", "/api/tokens/preview"] {
            let answer = harness.post(path, &alice, request.clone()).await;
            assert_eq!(
                (answer.status, answer.code()),
                (StatusCode::UNPROCESSABLE_ENTITY, "invalid-request"),
                "{path} {request}: {}",
                answer.text
            );
            assert_eq!(answer.body["field"], field, "{path} {request}: {}", answer.text);
            assert!(!answer.body["message"].as_str().unwrap().is_empty());
        }
    }
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body, json!({ "tokens": [] }), "nothing was signed");
}

/// The expiry that a token states, which is what binds its holders.
fn signed_expiry(harness: &Harness, token: &Value, key: &Value) -> Option<OffsetDateTime> {
    let keys = HashMap::from([("alice".to_owned(), public_key(key.as_str().unwrap()))]);
    let context = Context { now: harness.now(), keys: &keys, revoked: None, holder: None, asked: Vec::new() };
    token::verify(token.as_str().unwrap(), &context).expires
}

#[tokio::test]
async fn a_lifetime_counts_from_signing_whatever_the_preview_showed_and_an_expiry_stays_as_it_is() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let key = harness.get("/api/me", Some(&alice)).await.body["public-key"].clone();
    let base = json!({ "label": "A label", "subject": { "kind": "other", "id": "x" } });
    let with = |key: &str, value: Value| {
        let mut request = base.clone();
        request[key] = value;
        request
    };

    let request = with("lifetime-seconds", json!(28_800));
    let preview = harness.post("/api/tokens/preview", &alice, request.clone()).await;
    assert_eq!(preview.body["lifetime-seconds"], 28_800, "{}", preview.text);
    assert!(preview.body["datalog"].as_str().unwrap().contains("expires(2026-12-16T16:00:00Z);"), "{}", preview.text);
    harness.advance(time::Duration::minutes(90));
    let created = harness.post("/api/tokens", &alice, request).await.body;
    assert_eq!((&created["issued-at"], &created["expires-at"]), (&json!("2026-12-16T09:30:00Z"), &json!("2026-12-16T17:30:00Z")));
    assert_eq!(created["lifetime-seconds"], 28_800);
    assert_eq!(signed_expiry(&harness, &created["token"], &key), Some(datetime!(2026-12-16 17:30 UTC)));
    let id = created["id"].as_str().unwrap();
    assert_eq!(harness.get(&format!("/api/tokens/{id}"), Some(&alice)).await.body, created);

    let request = with("expires-at", json!("2026-12-16T17:00:00+01:00"));
    let preview = harness.post("/api/tokens/preview", &alice, request.clone()).await;
    assert_eq!(preview.body["lifetime-seconds"], Value::Null, "{}", preview.text);
    let created = harness.post("/api/tokens", &alice, request).await.body;
    assert_eq!((&created["expires-at"], &created["lifetime-seconds"]), (&json!("2026-12-16T16:00:00Z"), &Value::Null));
    assert_eq!(signed_expiry(&harness, &created["token"], &key), Some(datetime!(2026-12-16 16:00 UTC)));

    // Null and absent both mean neither, so a token that is given no time does not expire.
    let mut request = with("expires-at", Value::Null);
    request["lifetime-seconds"] = Value::Null;
    let created = harness.post("/api/tokens", &alice, request).await.body;
    assert_eq!((&created["expires-at"], &created["lifetime-seconds"]), (&Value::Null, &Value::Null));
    assert_eq!(signed_expiry(&harness, &created["token"], &key), None);
}

#[tokio::test]
async fn a_body_that_is_not_json_is_answered_400() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    for body in ["{", "not json", r#"{"label": "x", "subject": {"kind": "other", "id": "x"}} and more"#] {
        let request = Request::post("/api/tokens")
            .header(header::COOKIE, &alice.cookie)
            .header("kynes-operator", &alice.operator)
            .header(header::ORIGIN, PUBLIC_URL)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let answer = harness.send(request, None).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::BAD_REQUEST, "bad-request"), "{body}");
    }
}

#[tokio::test]
async fn the_preview_shows_the_authority_block_and_signs_and_stores_nothing() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let mut request = release_night("2026-12-17T08:00:00Z");
    request["directives"] = json!(["Say \"done\".\nThen stop."]);
    let answer = harness.post("/api/tokens/preview", &alice, request).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let datalog = answer.body["datalog"].as_str().unwrap();
    for line in [
        r#"label("Kynes release night");"#,
        r#"issuer("alice");"#,
        r#"grant("release", "wyrd-company/kynes");"#,
        r#"directive("Say \"done\".\nThen stop.");"#,
    ] {
        assert!(datalog.contains(line), "{line} is not in:\n{datalog}");
    }
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body, json!({ "tokens": [] }));
    assert!(harness.custody.private_key("alice").is_none(), "the preview needs no keypair and creates none");
}

#[tokio::test]
async fn the_grant_names_start_as_merge_and_release_and_any_operator_replaces_them() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let bob = harness.sign_in("bob").await;
    assert_eq!(harness.get("/api/grant-names", Some(&alice)).await.body, json!({ "names": ["merge", "release"] }));

    let names = json!({ "names": ["deploy", "merge"] });
    let replaced = harness.call(Method::PUT, "/api/grant-names", Some(&alice), Some(names.clone())).await;
    assert_eq!((replaced.status, &replaced.body), (StatusCode::OK, &names));
    assert_eq!(harness.get("/api/grant-names", Some(&bob)).await.body, names, "one list for every operator");

    for (names, field) in
        [(json!(["merge", "Merge"]), "names[1]"), (json!(["operator"]), "names[0]"), (json!(["merge", "merge"]), "names[1]")]
    {
        let answer = harness.call(Method::PUT, "/api/grant-names", Some(&bob), Some(json!({ "names": names }))).await;
        assert_eq!(
            (answer.status, answer.code(), answer.body["field"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, "invalid-request", Some(field))
        );
    }
    assert_eq!(harness.get("/api/grant-names", Some(&bob)).await.body, json!({ "names": ["deploy", "merge"] }));
}

#[tokio::test]
async fn the_private_key_is_in_no_response_and_no_database_row() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let mut texts = vec![harness.call(Method::POST, "/api/key", Some(&alice), None).await.text];
    let created = harness.post("/api/tokens", &alice, release_night("2026-12-17T08:00:00Z")).await;
    let id = created.body["id"].as_str().unwrap().to_owned();
    texts.push(created.text);
    for uri in ["/api/me".to_owned(), "/api/tokens?state=all".to_owned(), format!("/api/tokens/{id}"), "/api/public/operators".to_owned()] {
        texts.push(harness.get(&uri, Some(&alice)).await.text);
    }
    texts.push(harness.database_text());
    let private = harness.custody.private_key("alice").unwrap();
    for text in texts {
        assert!(!text.contains(&private.to_bytes_hex()), "{text}");
    }
}

/// A key custody stub that fails with an error carrying a sensitive OpenBao address.
struct FailingCustody(&'static str);

impl Custody for FailingCustody {
    fn create<'a>(&'a self, _operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        let detail = self.0;
        Box::pin(async move { Err(CustodyError(format!("OpenBao at {detail} refused the request"))) })
    }

    fn sign<'a>(&'a self, _operator: &'a str, _request: &'a ToSign, _clock: &'a Clock) -> BoxFuture<'a, Result<Signed, SignError>> {
        let detail = self.0;
        Box::pin(async move { Err(SignError::Custody(CustodyError(format!("OpenBao at {detail} refused the request")))) })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        let detail = self.0;
        Box::pin(async move { Err(CustodyError(format!("OpenBao at {detail} could not be reached"))) })
    }
}

#[tokio::test]
async fn health_and_5xx_errors_check_dependencies_and_redact_internal_paths() {
    let state_dir = tempfile::tempdir().unwrap();
    let store = Store::open(state_dir.path()).unwrap();
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let clock = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
    let read = clock.clone();
    let openbao_addr = "http://10.20.30.40:8200";
    let service = Arc::new(
        Service::new(store, Arc::new(FailingCustody(openbao_addr)), sessions)
            .with_clients(clients())
            .with_clock(Arc::new(move || *read.lock().unwrap())),
    );
    let harness =
        Harness { router: router(service.clone()), service, custody: Arc::new(Memory::new()), clock, openapi: OpenApi::load(), state_dir };

    // /healthz fails 503 when OpenBao is unreachable, without leaking the OpenBao address.
    let health = harness.get("/healthz", None).await;
    assert_eq!((health.status, health.code()), (StatusCode::SERVICE_UNAVAILABLE, "custody-unavailable"));
    assert!(!health.text.contains(openbao_addr), "OpenBao address leaked: {}", health.text);
    assert!(!health.text.contains("10.20.30.40"), "OpenBao host leaked: {}", health.text);

    // POST /api/key fails 503 without leaking the OpenBao address.
    let alice = harness.sign_in("alice").await;
    let created = harness.call(Method::POST, "/api/key", Some(&alice), None).await;
    assert_eq!((created.status, created.code()), (StatusCode::SERVICE_UNAVAILABLE, "custody-unavailable"));
    assert!(!created.text.contains(openbao_addr), "OpenBao address leaked: {}", created.text);

    // Storage failures return 503 without leaking the SQLite database path.
    let db_path = harness.state_dir.path().join(FILE_NAME);
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute("DROP TABLE tokens", []).unwrap();
    conn.execute("DROP TABLE operators", []).unwrap();
    drop(conn);

    let health_db = harness.get("/healthz", None).await;
    assert_eq!((health_db.status, health_db.code()), (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable"));
    assert!(!health_db.text.contains(FILE_NAME), "database file name leaked: {}", health_db.text);
    assert!(!health_db.text.contains(&harness.state_dir.path().display().to_string()), "state dir leaked: {}", health_db.text);

    let list_ops = harness.get("/api/public/operators", None).await;
    assert_eq!((list_ops.status, list_ops.code()), (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable"));
    assert!(!list_ops.text.contains(FILE_NAME), "database file name leaked: {}", list_ops.text);
    assert!(!list_ops.text.contains(&harness.state_dir.path().display().to_string()), "state dir leaked: {}", list_ops.text);
}

// The upgrade.

/// A state directory with the database that the released 0.1.4 wrote.
fn state_of_0_1_4() -> TempDir {
    let state_dir = tempfile::tempdir().unwrap();
    let connection = rusqlite::Connection::open(state_dir.path().join(FILE_NAME)).unwrap();
    connection.execute_batch(include_str!("fixtures/kynes-0.1.4.sql")).unwrap();
    state_dir
}

#[tokio::test]
async fn requests_stored_by_0_1_4_can_be_listed_approved_and_denied_after_the_upgrade() {
    let harness = Harness::open(state_of_0_1_4());
    let alice = harness.sign_in("alice").await;
    let bob = harness.operator_with_keypair("bob").await;

    let pending = harness.get("/api/requests", Some(&bob)).await;
    let pending = pending.body["requests"].as_array().unwrap();
    let labels: Vec<&str> = pending.iter().map(|entry| entry["requested"]["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["Release kynes", "Too broad"]);
    let all = harness.get("/api/requests?state=all", Some(&alice)).await;
    let all = all.body["requests"].as_array().unwrap();
    let decided: BTreeSet<(&str, &str)> = all
        .iter()
        .filter(|entry| entry["decided-by"] == "alice")
        .map(|entry| (entry["status"].as_str().unwrap(), entry["requested"]["label"].as_str().unwrap()))
        .collect();
    assert_eq!(decided, BTreeSet::from([("approved", "Approved before the upgrade"), ("denied", "Denied before the upgrade")]));
    assert!(all.iter().all(|entry| entry["kind"] == "token" && entry["client"] == Value::Null), "{all:?}");
    let tokens = harness.get("/api/tokens", Some(&alice)).await;
    assert_eq!(tokens.body["tokens"][0]["label"], "Approved before the upgrade");

    let [release, broad] = [&pending[0], &pending[1]].map(|entry| entry["id"].as_str().unwrap());
    let approved = harness.post(&format!("/api/requests/{release}/approve"), &bob, pending[0]["requested"].clone()).await;
    assert_eq!(approved.status, StatusCode::CREATED, "{}", approved.text);
    assert!(approved.body["token"]["token"].as_str().unwrap().starts_with("kynes.bob."));
    let denied = harness.call(Method::POST, &format!("/api/requests/{broad}/deny"), Some(&alice), None).await;
    assert_eq!((denied.status, &denied.body["status"]), (StatusCode::OK, &json!("denied")), "{}", denied.text);
    assert_eq!(harness.get("/api/requests", Some(&bob)).await.body, json!({ "requests": [] }));

    // The upgraded database opens again with what was decided.
    let Harness { router, service, state_dir, .. } = harness;
    drop((router, service));
    let harness = Harness::open(state_dir);
    let read = harness.get(&format!("/api/requests/{release}"), Some(&bob)).await;
    assert_eq!((&read.body["status"], &read.body["client"]), (&json!("approved"), &Value::Null), "{}", read.text);
}

// Requests.

#[tokio::test]
async fn a_token_request_is_submitted_reviewed_edited_approved_and_verified() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;

    // An agent submits a token request with its client's credentials.
    let proposed = release_night("2026-12-17T08:00:00Z");
    let submitted = harness.submit(&proposed).await;
    assert_eq!(submitted.status, StatusCode::CREATED, "{}", submitted.text);
    let id = submitted.body["id"].as_str().unwrap().to_owned();
    assert_eq!(submitted.body["status"], "pending");
    assert_eq!(submitted.body["review-url"], format!("{PUBLIC_URL}/requests/{id}"));
    assert!(!submitted.text.contains("Kynes release night"), "the answer holds nothing of the content");

    // Both operators see the pending request.
    let pending = harness.get("/api/requests", Some(&alice)).await;
    assert_eq!(pending.status, StatusCode::OK);
    assert_eq!(pending.body["requests"].as_array().unwrap().len(), 1);
    let entry = &pending.body["requests"][0];
    assert_eq!((&entry["id"], &entry["kind"], &entry["client"]), (&json!(id), &json!("token"), &json!("workspace")));
    assert_eq!(entry["requested"].get("kind"), None, "the kind is not part of the content");
    assert_eq!(harness.get("/api/requests", Some(&bob)).await.body["requests"].as_array().unwrap().len(), 1);

    // Operator alice edits the request before approving and signing it.
    let edited = json!({
        "label": "Kynes release night (narrowed)",
        "subject": { "kind": "t3-thread", "id": "lead-thread" },
        "operator-choice": { "delegable": false },
        "grants": [{ "name": "merge", "value": "wyrd-company/kynes", "delegable": true }],
        "directives": ["Do not merge until CI is green", "Check release notes"],
        "expires-at": "2026-12-16T16:00:00Z"
    });
    harness.advance(time::Duration::minutes(5));
    let approved = harness.post(&format!("/api/requests/{id}/approve"), &alice, edited.clone()).await;
    assert_eq!(approved.status, StatusCode::CREATED, "{}", approved.text);
    assert_eq!(approved.body["request"]["status"], "approved");
    assert_eq!(approved.body["request"]["decided-by"], "alice");
    assert_eq!(approved.body["request"]["client"], "workspace");
    assert_eq!(approved.body["request"]["requested"]["label"], "Kynes release night");
    assert_eq!(approved.body["request"]["approved"]["label"], "Kynes release night (narrowed)");
    let token_id = approved.body["token"]["id"].as_str().unwrap().to_owned();
    assert_eq!(approved.body["request"]["token-id"], token_id);

    // The signed token carries the edited grants and directives and verifies with alice's public key.
    let token_str = approved.body["token"]["token"].as_str().unwrap();
    let published = harness.get("/api/public/operators/alice", None).await;
    let keys = HashMap::from([("alice".to_owned(), public_key(published.body["public-key"].as_str().unwrap()))]);
    let context = Context {
        now: harness.now(),
        keys: &keys,
        revoked: Some(HashSet::new()),
        holder: Some(vec!["t3-thread:lead-thread".parse().unwrap()]),
        asked: vec!["merge=wyrd-company/kynes".parse().unwrap(), "release=wyrd-company/kynes".parse().unwrap()],
    };
    let verification = token::verify(token_str, &context);
    assert!(verification.valid, "{verification:?}");
    assert_eq!(verification.label.as_deref(), Some("Kynes release night (narrowed)"));
    assert!(verification.asked[0].held);
    assert!(!verification.asked[1].held, "removed grant must not be issued");
    assert_eq!(verification.directives.len(), 2);

    // Pending list is now empty; alice sees it in state=all, bob cannot read alice's decided request.
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body["requests"].as_array().unwrap().len(), 0);
    assert_eq!(harness.get("/api/requests?state=all", Some(&alice)).await.body["requests"].as_array().unwrap().len(), 1);
    assert_eq!(harness.get("/api/requests?state=all", Some(&bob)).await.body["requests"].as_array().unwrap().len(), 0);
    assert_eq!(harness.get(&format!("/api/requests/{id}"), Some(&bob)).await.status, StatusCode::NOT_FOUND);

    // Repeat approval and denial after approval are refused without duplicate issuance.
    let repeat_approve = harness.post(&format!("/api/requests/{id}/approve"), &alice, edited.clone()).await;
    assert_eq!((repeat_approve.status, repeat_approve.code()), (StatusCode::CONFLICT, "request-already-decided"));
    let deny_after = harness.call(Method::POST, &format!("/api/requests/{id}/deny"), Some(&alice), None).await;
    assert_eq!((deny_after.status, deny_after.code()), (StatusCode::CONFLICT, "request-already-decided"));
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_denied_request_and_repeat_decisions_refuse_duplicates() {
    let harness = Harness::new();
    // An operator without a keypair can still deny a pending request.
    let alice = harness.sign_in("alice").await;
    let bob = harness.operator_with_keypair("bob").await;

    let proposed = release_night("2026-12-17T08:00:00Z");
    let submitted = harness.submit(&proposed).await;
    let id = submitted.body["id"].as_str().unwrap().to_owned();

    // Approving without a keypair returns 409 no-keypair and keeps the request pending.
    let no_key = harness.post(&format!("/api/requests/{id}/approve"), &alice, proposed.clone()).await;
    assert_eq!((no_key.status, no_key.code()), (StatusCode::CONFLICT, "no-keypair"));
    assert_eq!(harness.get(&format!("/api/requests/{id}"), Some(&alice)).await.body["status"], "pending");

    // Denying succeeds and marks the request denied.
    let denied = harness.call(Method::POST, &format!("/api/requests/{id}/deny"), Some(&alice), None).await;
    assert_eq!(denied.status, StatusCode::OK, "{}", denied.text);
    assert_eq!(denied.body["status"], "denied");
    assert_eq!(denied.body["decided-by"], "alice");
    assert_eq!(denied.body["token-id"], Value::Null);

    // Repeat deny or approve after deny returns 409 request-already-decided and issues no token.
    let deny_again = harness.call(Method::POST, &format!("/api/requests/{id}/deny"), Some(&alice), None).await;
    assert_eq!((deny_again.status, deny_again.code()), (StatusCode::CONFLICT, "request-already-decided"));
    let approve_after = harness.post(&format!("/api/requests/{id}/approve"), &bob, proposed).await;
    assert_eq!((approve_after.status, approve_after.code()), (StatusCode::CONFLICT, "request-already-decided"));
    assert_eq!(harness.get("/api/tokens?state=all", Some(&bob)).await.body["tokens"].as_array().unwrap().len(), 0);
}

/// A custody wrapper that pauses during signing and counts how many times `sign` is invoked.
struct DelayedCountingCustody {
    inner: Memory,
    sign_calls: AtomicUsize,
}

impl Custody for DelayedCountingCustody {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        self.inner.create(operator)
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a ToSign, clock: &'a Clock) -> BoxFuture<'a, Result<Signed, SignError>> {
        self.sign_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            self.inner.sign(operator, request, clock).await
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        self.inner.check()
    }
}

#[tokio::test]
async fn concurrent_decisions_issue_at_most_one_token() {
    let state_dir = tempfile::tempdir().unwrap();
    let store = Store::open(state_dir.path()).unwrap();
    let custody = Arc::new(DelayedCountingCustody { inner: Memory::new(), sign_calls: AtomicUsize::new(0) });
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let clock = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
    let read = clock.clone();
    let service = Arc::new(
        Service::new(store, custody.clone(), sessions).with_clients(clients()).with_clock(Arc::new(move || *read.lock().unwrap())),
    );
    let harness =
        Harness { router: router(service.clone()), service, custody: Arc::new(Memory::new()), clock, openapi: OpenApi::load(), state_dir };

    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let id = harness.submit(&proposed).await.body["id"].as_str().unwrap().to_owned();

    // Race two concurrent approvals and a concurrent denial against the same pending request.
    let approve_url = format!("/api/requests/{id}/approve");
    let deny_url = format!("/api/requests/{id}/deny");
    let (first, second, deny) = tokio::join!(
        harness.post(&approve_url, &alice, proposed.clone()),
        harness.post(&approve_url, &bob, proposed.clone()),
        harness.call(Method::POST, &deny_url, Some(&alice), None),
    );
    let statuses = [first.status, second.status, deny.status];
    let created_count = statuses.iter().filter(|&&s| s == StatusCode::CREATED).count();
    let denied_count = statuses.iter().filter(|&&s| s == StatusCode::OK).count();
    let conflict_count = statuses.iter().filter(|&&s| s == StatusCode::CONFLICT).count();
    assert_eq!(created_count + denied_count, 1, "exactly one decision must win: {statuses:?}");
    assert_eq!(conflict_count, 2, "both losing racers must receive 409: {statuses:?}");
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), created_count, "custody.sign must run at most once");

    let alice_tokens = harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().len();
    let bob_tokens = harness.get("/api/tokens?state=all", Some(&bob)).await.body["tokens"].as_array().unwrap().len();
    assert_eq!(alice_tokens + bob_tokens, created_count, "total stored tokens must equal winning approvals");
}

#[tokio::test]
async fn a_submission_needs_json_and_its_fields_are_validated() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let credentials = basic(WORKSPACE);
    let send = |content_type: &'static str, body: Vec<u8>| {
        let request = Request::post("/api/agent/requests").header(header::AUTHORIZATION, &credentials);
        harness.send(request.header(header::CONTENT_TYPE, content_type).body(Body::from(body)).unwrap(), None)
    };
    let answer = send("text/plain", b"{}".to_vec()).await;
    assert_eq!((answer.status, answer.code()), (StatusCode::UNSUPPORTED_MEDIA_TYPE, "not-json"));
    for body in ["", "{", "{} {}"] {
        let answer = send("application/json", body.as_bytes().to_vec()).await;
        assert!([StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY].contains(&answer.status), "{body:?}: {}", answer.text);
    }
    // Bodies above 64 KiB and beyond Axum's 2 MiB default both return documented JSON 400 bad-request.
    for size in [65_537_usize, 2_097_153_usize] {
        let answer = send("application/json", vec![b' '; size]).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::BAD_REQUEST, "bad-request"), "size {size}: {}", answer.text);
    }

    let proposed = submission(&json!({ "label": "Fine", "subject": { "kind": "other", "id": "x" } }));
    let with = |field: &str, value: Value| {
        let mut body = proposed.clone();
        body[field] = value;
        body
    };
    let without = |field: &str| {
        let mut body = proposed.clone();
        body.as_object_mut().unwrap().remove(field);
        body
    };
    for (body, field) in [
        // Missing and unknown kinds, and token fields submitted for another kind.
        (without("kind"), "kind"),
        (with("kind", json!("voucher")), "subject"),
        (with("kind", json!("template")), "requested-by"),
        (with("kind", json!("grant")), "kind"),
        // A field of another kind, or of none.
        (with("requested-by", json!({ "kind": "other", "id": "x" })), "requested-by"),
        (with("voucher", Value::Null), "voucher"),
        (with("client", json!("other")), "client"),
        (with("grants", json!([{ "name": "operator", "value": "alice", "delegable": false }])), "grants[0]"),
        (with("grants", json!(vec![json!({ "name": "merge", "value": "x", "delegable": false }); 101])), "grants"),
        (with("directives", json!(vec!["x"; 101])), "directives"),
        (with("subject", json!({ "kind": "person", "id": "x" })), "subject.kind"),
        // A hash that is not one, and none.
        (with("pickup-hash", json!("0123456789abcdef0123456789abcdef")), "pickup-hash"),
        (with("pickup-hash", json!("0123456789ABCDEF".repeat(4))), "pickup-hash"),
        (with("pickup-hash", json!("é".repeat(32))), "pickup-hash"),
        (with("pickup-hash", Value::Null), "pickup-hash"),
        (without("pickup-hash"), "pickup-hash"),
    ] {
        let answer = harness.agent_call(Method::POST, "/api/agent/requests", Some(&credentials), Some(body.clone())).await;
        let refused = (answer.status, answer.code(), answer.body["field"].as_str());
        assert_eq!(refused, (StatusCode::UNPROCESSABLE_ENTITY, "invalid-request", Some(field)), "{body}: {}", answer.text);
    }
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body, json!({ "requests": [] }), "nothing was stored");
}

#[tokio::test]
async fn the_review_url_never_exposes_credentials_from_public_url() {
    let state_dir = tempfile::tempdir().unwrap();
    let store = Store::open(state_dir.path()).unwrap();
    let custody = Arc::new(Memory::new());
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse("https://fixture:fake-password@kynes.example.com/").unwrap());
    let clock = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
    let read = clock.clone();
    let service = Arc::new(
        Service::new(store, custody.clone(), sessions).with_clients(clients()).with_clock(Arc::new(move || *read.lock().unwrap())),
    );
    let harness = Harness { router: router(service.clone()), service, custody, clock, openapi: OpenApi::load(), state_dir };

    let proposed = release_night("2026-12-17T08:00:00Z");
    let submitted = harness.submit(&proposed).await;
    assert_eq!(submitted.status, StatusCode::CREATED, "{}", submitted.text);
    let review_url = submitted.body["review-url"].as_str().unwrap();
    assert!(review_url.starts_with("https://kynes.example.com/requests/"), "{review_url}");
    assert!(!review_url.contains("fixture") && !review_url.contains("fake-password"), "credentials leaked: {review_url}");
}

#[tokio::test]
async fn non_decider_cannot_distinguish_approved_from_denied_in_conflict_responses() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let proposed = release_night("2026-12-17T08:00:00Z");

    let submit_one = || async { harness.submit(&proposed).await.body["id"].as_str().unwrap().to_owned() };
    let approved_id = submit_one().await;
    let denied_id = submit_one().await;

    assert_eq!(harness.post(&format!("/api/requests/{approved_id}/approve"), &bob, proposed.clone()).await.status, StatusCode::CREATED);
    assert_eq!(harness.call(Method::POST, &format!("/api/requests/{denied_id}/deny"), Some(&bob), None).await.status, StatusCode::OK);

    // Alice's stale approve and deny on both requests must return the identical neutral 409 message.
    let a_approve_on_approved = harness.post(&format!("/api/requests/{approved_id}/approve"), &alice, proposed.clone()).await;
    let a_approve_on_denied = harness.post(&format!("/api/requests/{denied_id}/approve"), &alice, proposed.clone()).await;
    let a_deny_on_approved = harness.call(Method::POST, &format!("/api/requests/{approved_id}/deny"), Some(&alice), None).await;
    let a_deny_on_denied = harness.call(Method::POST, &format!("/api/requests/{denied_id}/deny"), Some(&alice), None).await;

    for answer in [&a_approve_on_approved, &a_approve_on_denied, &a_deny_on_approved, &a_deny_on_denied] {
        assert_eq!((answer.status, answer.code()), (StatusCode::CONFLICT, "request-already-decided"), "{}", answer.text);
        assert_eq!(answer.body["message"], "This request has already been decided.", "{}", answer.text);
    }
}

/// A custody wrapper that fails the first `sign` call and succeeds afterwards, counting invocations.
struct FailOnceCustody {
    inner: Memory,
    fail_next: AtomicBool,
    sign_calls: AtomicUsize,
}

impl Custody for FailOnceCustody {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        self.inner.create(operator)
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a ToSign, clock: &'a Clock) -> BoxFuture<'a, Result<Signed, SignError>> {
        self.sign_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Box::pin(async { Err(SignError::Custody(CustodyError("transient custody outage".to_owned()))) });
        }
        self.inner.sign(operator, request, clock)
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        self.inner.check()
    }
}

#[tokio::test]
async fn failure_before_signing_allows_retry_and_failure_after_signing_never_re_signs() {
    // Stage 1: custody fails before signing -> claim released back to pending -> retry signs once and succeeds.
    let state_dir = tempfile::tempdir().unwrap();
    let store = Store::open(state_dir.path()).unwrap();
    let custody = Arc::new(FailOnceCustody { inner: Memory::new(), fail_next: AtomicBool::new(true), sign_calls: AtomicUsize::new(0) });
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let clock = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
    let read = clock.clone();
    let service = Arc::new(
        Service::new(store, custody.clone(), sessions).with_clients(clients()).with_clock(Arc::new(move || *read.lock().unwrap())),
    );
    let harness =
        Harness { router: router(service.clone()), service, custody: Arc::new(Memory::new()), clock, openapi: OpenApi::load(), state_dir };

    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let id1 = harness.submit(&proposed).await.body["id"].as_str().unwrap().to_owned();

    let failed = harness.post(&format!("/api/requests/{id1}/approve"), &alice, proposed.clone()).await;
    assert_eq!((failed.status, failed.code()), (StatusCode::SERVICE_UNAVAILABLE, "custody-unavailable"));
    assert_eq!(harness.get(&format!("/api/requests/{id1}"), Some(&alice)).await.body["status"], "pending");

    let retried = harness.post(&format!("/api/requests/{id1}/approve"), &alice, proposed.clone()).await;
    assert_eq!(retried.status, StatusCode::CREATED, "{}", retried.text);
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 2, "one failed attempt plus one successful sign");

    // Stage 2: signing succeeds, then SQLite token insert fails once -> request is NOT reopened to pending,
    // and retry persists the already-signed token without invoking custody.sign again.
    let id2 = harness.submit(&proposed).await.body["id"].as_str().unwrap().to_owned();
    let calls_before = custody.sign_calls.load(Ordering::SeqCst);

    let db_path = harness.state_dir.path().join(FILE_NAME);
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TRIGGER fail_token_insert BEFORE INSERT ON tokens BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
            .unwrap();
    }

    let storage_failed = harness.post(&format!("/api/requests/{id2}/approve"), &alice, proposed.clone()).await;
    assert_eq!((storage_failed.status, storage_failed.code()), (StatusCode::SERVICE_UNAVAILABLE, "token-not-stored"));
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), calls_before + 1);
    let listed = harness.get("/api/requests", Some(&alice)).await;
    let statuses: Vec<&Value> = listed.body["requests"].as_array().unwrap().iter().map(|entry| &entry["status"]).collect();
    assert_eq!(statuses, ["issuing"], "it does not go back to pending");

    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("DROP TRIGGER fail_token_insert;").unwrap();
    }

    // Narrowing the grants on retry must be refused rather than returning the broader already-signed token.
    let narrowed = json!({
        "label": "Kynes release night",
        "subject": { "kind": "t3-thread", "id": "lead-thread" },
        "operator-choice": { "delegable": true },
        "grants": [{ "name": "merge", "value": "wyrd-company/kynes", "delegable": true }],
        "directives": ["Do not merge until CI is green"],
        "expires-at": "2026-12-17T08:00:00Z"
    });
    let edited_retry = harness.post(&format!("/api/requests/{id2}/approve"), &alice, narrowed).await;
    assert_eq!((edited_retry.status, edited_retry.code()), (StatusCode::CONFLICT, "request-already-decided"), "{}", edited_retry.text);
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), calls_before + 1, "edited retry must not re-sign");

    // Retrying with the exact original terms finishes persisting the already-signed token with no extra sign call.
    let persisted = harness.post(&format!("/api/requests/{id2}/approve"), &alice, proposed.clone()).await;
    assert_eq!(persisted.status, StatusCode::CREATED, "{}", persisted.text);
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), calls_before + 1, "retry must not re-sign");
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().len(), 2);

    // Stage 3: post-sign storage failure followed by a full service restart keeps the uncertain/signed claim closed
    // so retrying after restart returns 409 and never invokes custody.sign a second time.
    let id3 = harness.submit(&proposed).await.body["id"].as_str().unwrap().to_owned();
    let calls_before_restart = custody.sign_calls.load(Ordering::SeqCst);
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TRIGGER fail_token_insert BEFORE INSERT ON tokens BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
            .unwrap();
    }
    let failed_before_restart = harness.post(&format!("/api/requests/{id3}/approve"), &alice, proposed.clone()).await;
    assert_eq!((failed_before_restart.status, failed_before_restart.code()), (StatusCode::SERVICE_UNAVAILABLE, "token-not-stored"));
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), calls_before_restart + 1);

    // Simulate service restart: drop router and service (releasing kynes.lock), drop trigger, and reopen the same state dir.
    let state_dir = harness.state_dir;
    drop(harness.router);
    drop(harness.service);
    {
        let conn = rusqlite::Connection::open(state_dir.path().join(FILE_NAME)).unwrap();
        conn.execute_batch("DROP TRIGGER fail_token_insert;").unwrap();
    }
    let reopened_store = Store::open(state_dir.path()).unwrap();
    let clock2 = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
    let read2 = clock2.clone();
    let service2 = Arc::new(
        Service::new(reopened_store, custody.clone(), Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap()))
            .with_clients(clients())
            .with_clock(Arc::new(move || *read2.lock().unwrap())),
    );
    let restarted = Harness {
        router: router(service2.clone()),
        service: service2,
        custody: Arc::new(Memory::new()),
        clock: clock2,
        openapi: OpenApi::load(),
        state_dir,
    };

    assert_eq!(restarted.get("/api/requests", Some(&alice)).await.body["requests"].as_array().unwrap().len(), 0);
    let after_restart = restarted.post(&format!("/api/requests/{id3}/approve"), &alice, proposed).await;
    assert_eq!((after_restart.status, after_restart.code()), (StatusCode::CONFLICT, "request-already-decided"), "{}", after_restart.text);
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), calls_before_restart + 1, "restart must never trigger a second sign");
}

/// A custody wrapper that pauses inside `sign` on an explicit barrier so disconnect tests are deterministic.
struct BarrierCustody {
    inner: Memory,
    sign_calls: AtomicUsize,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl Custody for BarrierCustody {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        self.inner.create(operator)
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a ToSign, clock: &'a Clock) -> BoxFuture<'a, Result<Signed, SignError>> {
        self.sign_calls.fetch_add(1, Ordering::SeqCst);
        let entered = self.entered.clone();
        let release = self.release.clone();
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            self.inner.sign(operator, request, clock).await
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        self.inner.check()
    }
}

#[tokio::test]
async fn client_disconnect_during_signing_completes_without_stranding_request() {
    use tokio::io::AsyncWriteExt;

    let state_dir = tempfile::tempdir().unwrap();
    let store = Store::open(state_dir.path()).unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let custody = Arc::new(BarrierCustody {
        inner: Memory::new(),
        sign_calls: AtomicUsize::new(0),
        entered: entered.clone(),
        release: release.clone(),
    });
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let clock = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
    let read = clock.clone();
    let service = Arc::new(
        Service::new(store, custody.clone(), sessions).with_clients(clients()).with_clock(Arc::new(move || *read.lock().unwrap())),
    );
    let app = router(service.clone());
    let harness = Harness {
        router: app.clone(),
        service: service.clone(),
        custody: Arc::new(Memory::new()),
        clock,
        openapi: OpenApi::load(),
        state_dir,
    };

    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let id = harness.submit(&proposed).await.body["id"].as_str().unwrap().to_owned();

    // Serve over real TCP, send the approve request, wait until signing begins, then drop the TCP socket while signing is paused.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let body = proposed.to_string();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let raw_request = format!(
        "POST /api/requests/{id}/approve HTTP/1.1\r\nHost: {addr}\r\nOrigin: {PUBLIC_URL}\r\nCookie: {}\r\nKynes-Operator: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        alice.cookie,
        alice.operator,
        body.len()
    );
    stream.write_all(raw_request.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified()).await.expect("approval entered signing");
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 1);
    drop(stream);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    release.notify_one();

    // Poll with a generous bound for the detached approval task to finish signing and committing.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let detail = harness.get(&format!("/api/requests/{id}"), Some(&alice)).await;
        if detail.status == StatusCode::OK {
            assert_eq!(detail.body["status"], "approved");
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "request was stranded in issuing: {}", detail.text);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    server.abort();
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().len(), 1);
}

// Sending a submission again.

#[tokio::test]
async fn the_same_submission_sent_again_is_answered_with_its_request_and_creates_no_other() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-16T09:00:00Z");
    let pickup = Pickup::new();
    let body = pickup.submission(&proposed);
    let first = harness.submit_body(&body).await;
    assert_eq!((first.status, &first.body["status"]), (StatusCode::CREATED, &json!("pending")), "{}", first.text);
    assert_eq!(first.body["id"], pickup.id(), "the client knows the id before it submits");

    // The expiry it asks for has passed since, which would refuse a new one.
    harness.advance(time::Duration::hours(2));
    let again = harness.submit_body(&body).await;
    assert_eq!((again.status, &again.body), (StatusCode::OK, &first.body), "{}", again.text);
    assert_eq!(harness.submit_body(&submission(&proposed)).await.body["field"], "expires-at");
    // Two at once.
    let at_once = Pickup::new().submission(&release_night("2026-12-17T09:00:00Z"));
    let (one, other) = tokio::join!(harness.submit_body(&at_once), harness.submit_body(&at_once));
    assert_eq!(BTreeSet::from([one.status, other.status]), BTreeSet::from([StatusCode::OK, StatusCode::CREATED]));
    assert_eq!(one.body, other.body);
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body["requests"].as_array().unwrap().len(), 2);

    // Once it is decided, the same submission says so, with nothing of what was decided.
    let denied = harness.deny(&pickup, &alice).await;
    assert_eq!(denied.status, StatusCode::OK, "{}", denied.text);
    let again = harness.submit_body(&body).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("denied")), "{}", again.text);
    let approved = Pickup::new();
    let (proposed, body) = (release_night("2026-12-17T09:00:00Z"), approved.submission(&release_night("2026-12-17T09:00:00Z")));
    harness.submit_body(&body).await;
    assert_eq!(harness.approve(&approved, &alice, &proposed).await.status, StatusCode::CREATED);
    let again = harness.submit_body(&body).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")), "{}", again.text);
    assert_eq!(again.body.as_object().unwrap().len(), 4, "{}", again.text);
}

/// The command line sends it again after a server error alone, and takes a refusal for the end of the request.
#[tokio::test]
async fn a_request_that_cannot_be_stored_is_answered_with_a_server_error_and_can_be_sent_again() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let body = submission(&release_night("2026-12-17T08:00:00Z"));
    let database = rusqlite::Connection::open(harness.state_dir.path().join(FILE_NAME)).unwrap();
    let refuse = "CREATE TRIGGER fail_request BEFORE INSERT ON requests BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    database.execute_batch(refuse).unwrap();
    let failed = harness.submit_body(&body).await;
    assert_eq!((failed.status, failed.code()), (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable"), "{}", failed.text);
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body, json!({ "requests": [] }));
    database.execute_batch("DROP TRIGGER fail_request;").unwrap();
    assert_eq!(harness.submit_body(&body).await.status, StatusCode::CREATED);
    assert_eq!(harness.submit_body(&body).await.status, StatusCode::OK);
}

#[tokio::test]
async fn another_submission_with_a_pickup_hash_in_use_is_refused_and_stores_nothing() {
    let harness = Harness::open(state_of_0_1_4());
    let alice = harness.sign_in("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    let before = harness.get("/api/requests?state=all", Some(&alice)).await.body;

    let mut other_label = pickup.submission(&proposed);
    other_label["label"] = json!("Something else");
    // A hash that only starts as the other one does would have the same id, as would one made from the id of a request 0.1.4 stored.
    let mut same_id = pickup.submission(&proposed);
    same_id["pickup-hash"] = json!(format!("{}{}", pickup.id(), "0".repeat(32)));
    let mut old_id = pickup.submission(&proposed);
    old_id["pickup-hash"] = json!(format!("5502c44a3745ad6c55500f84099d915d{}", "0".repeat(32)));
    for body in [&other_label, &same_id, &old_id] {
        let answer = harness.submit_body(body).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::CONFLICT, "pickup-hash-in-use"), "{}", answer.text);
    }
    // The same content written differently is another body.
    let spaced = serde_json::to_string_pretty(&pickup.submission(&proposed)).unwrap();
    let request = Request::post("/api/agent/requests").header(header::AUTHORIZATION, basic(WORKSPACE));
    let request = request.header(header::CONTENT_TYPE, "application/json").body(Body::from(spaced)).unwrap();
    assert_eq!(harness.send(request, None).await.code(), "pickup-hash-in-use");
    assert_eq!(harness.get("/api/requests?state=all", Some(&alice)).await.body, before);
}

// Collecting.

#[tokio::test]
async fn whoever_has_the_pickup_secret_collects_the_token_as_approved_for_as_long_as_it_is_live() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    let pending = harness.collect(&pickup, 0).await;
    assert_eq!((pending.status, &pending.body), (StatusCode::OK, &json!({ "status": "pending" })));
    assert_eq!(pending.headers[header::CACHE_CONTROL], "no-store");

    let mut edited = proposed.clone();
    edited["grants"] = json!([{ "name": "merge", "value": "wyrd-company/kynes", "delegable": false }]);
    let approved = harness.approve(&pickup, &alice, &edited).await;
    let token = &approved.body["token"]["token"];
    for client in [WORKSPACE, WORKSPACE, OTHER] {
        let body = json!({ "pickup-secret": pickup.secret });
        let collected = harness.agent_call(Method::POST, &pickup.uri(), Some(&basic(client)), Some(body)).await;
        assert_eq!(collected.body, json!({ "status": "approved", "token": token }), "{}", collected.text);
        assert_eq!(collected.headers[header::CACHE_CONTROL], "no-store");
    }

    // No row holds the secret, and what the operator sees does not hold its hash.
    assert!(!harness.database_text().contains(&pickup.secret));
    assert!(harness.database_text().contains(&pickup.hash()), "the search reads the rows");
    assert!(!approved.text.contains(&pickup.hash()[32..]), "{}", approved.text);

    // It is live up to and at its expiry.
    harness.advance(time::Duration::hours(24));
    assert_eq!(harness.collect(&pickup, 0).await.body["status"], "approved");
    harness.advance(time::Duration::seconds(1));
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "expired" }));
    let token_id = approved.body["token"]["id"].as_str().unwrap();
    let alice = harness.sign_in("alice").await;
    let revoked = harness.call(Method::POST, &format!("/api/tokens/{token_id}/revoke"), Some(&alice), None).await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.text);
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "revoked" }));
}

#[tokio::test]
async fn an_unknown_id_a_wrong_secret_and_a_request_without_one_get_the_same_answer() {
    let harness = Harness::open(state_of_0_1_4());
    let bob = harness.operator_with_keypair("bob").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let (pickup, other) = (harness.submit_to_collect(&proposed).await, harness.submit_to_collect(&proposed).await);
    assert_eq!(harness.approve(&pickup, &bob, &proposed).await.status, StatusCode::CREATED);
    let mut answers = BTreeSet::new();
    for (id, secret) in [
        ("0123456789abcdef0123456789abcdef", pickup.secret.as_str()),
        (&pickup.id(), &other.secret),
        (&pickup.id(), ""),
        (&pickup.id(), &pickup.hash()),
        // Stored by 0.1.4: one approved, one pending.
        ("f9a63ed8ce9aced98589f2435cd9a02d", &pickup.secret),
        ("5502c44a3745ad6c55500f84099d915d", ""),
    ] {
        // It is not held open either, which would tell them apart.
        let body = json!({ "pickup-secret": secret, "wait-seconds": 30 });
        let uri = format!("/api/agent/requests/{id}/pickup");
        let answer = harness.agent_call(Method::POST, &uri, Some(&basic(WORKSPACE)), Some(body)).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::NOT_FOUND, "not-found"), "{id}: {}", answer.text);
        assert_eq!(answer.headers[header::CACHE_CONTROL], "no-store");
        answers.insert(answer.text);
    }
    assert_eq!(answers.len(), 1, "{answers:?}");

    for (body, field) in [
        (json!({ "pickup-secret": pickup.secret, "wait-seconds": 31 }), "wait-seconds"),
        (json!({ "pickup-secret": pickup.secret, "wait-seconds": -1 }), "wait-seconds"),
        (json!({ "pickup-secret": 5 }), "pickup-secret"),
        (json!({ "wait-seconds": 1 }), "pickup-secret"),
        (json!({ "pickup-secret": pickup.secret, "token": true }), "token"),
    ] {
        let answer = harness.agent_call(Method::POST, &pickup.uri(), Some(&basic(WORKSPACE)), Some(body)).await;
        let refused = (answer.status, answer.code(), answer.body["field"].as_str());
        assert_eq!(refused, (StatusCode::UNPROCESSABLE_ENTITY, "invalid-request", Some(field)), "{}", answer.text);
    }
}

#[tokio::test]
async fn a_pickup_is_held_until_the_request_is_decided_or_the_wait_is_over() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let started = std::time::Instant::now();
    let pickup = harness.submit_to_collect(&proposed).await;
    assert_eq!(harness.collect(&pickup, 1).await.body, json!({ "status": "pending" }));
    assert!(started.elapsed() >= std::time::Duration::from_secs(1), "it was held");

    // Another request's decision does not end the wait; this one's does, whatever it is.
    let (other, denied) = (harness.submit_to_collect(&proposed).await, harness.submit_to_collect(&proposed).await);
    let started = std::time::Instant::now();
    let decide = async {
        for (request, approve) in [(&other, false), (&pickup, true), (&denied, false)] {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let decided = if approve { harness.approve(request, &alice, &proposed).await } else { harness.deny(request, &alice).await };
            assert!(decided.status.is_success(), "{}", decided.text);
        }
    };
    let (approved, denied, ()) = tokio::join!(harness.collect(&pickup, 30), harness.collect(&denied, 30), decide);
    assert_eq!((&approved.body["status"], &denied.body), (&json!("approved"), &json!({ "status": "denied" })));
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());

    // A service that stops does not wait for it.
    let undecided = harness.submit_to_collect(&proposed).await;
    let started = std::time::Instant::now();
    let stop = async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        harness.service.stop_waiting();
    };
    let (stopped, ()) = tokio::join!(harness.collect(&undecided, 30), stop);
    assert_eq!(stopped.body, json!({ "status": "pending" }));
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_secret_changed_while_a_pickup_waits_delivers_nothing() {
    let secrets = tempfile::tempdir().unwrap();
    let path = secrets.path().join("workspace");
    std::fs::write(&path, WORKSPACE.1).unwrap();
    let mut harness = Harness::new();
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let state_dir = tempfile::tempdir().unwrap();
    let source = Secret { source: SecretSource::File(path.clone()), dir: Default::default() };
    let clock = harness.clock.clone();
    let service = Service::new(Store::open(state_dir.path()).unwrap(), Arc::new(Memory::new()), sessions)
        .with_clients(Clients::new([("workspace".to_owned(), source)].into()))
        .with_clock(Arc::new(move || *clock.lock().unwrap()));
    harness.service = Arc::new(service);
    harness.router = router(harness.service.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    for (contents, code) in
        [(Some("another-client-secret-of-at-least-32-characters"), "client-unauthorized"), (None, "client-secret-unavailable")]
    {
        std::fs::write(&path, WORKSPACE.1).unwrap();
        let (approved, undecided) = (harness.submit_to_collect(&proposed).await, harness.submit_to_collect(&proposed).await);
        let change = async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            match contents {
                Some(contents) => std::fs::write(&path, contents).unwrap(),
                None => std::fs::remove_file(&path).unwrap(),
            }
            assert_eq!(harness.approve(&approved, &alice, &proposed).await.status, StatusCode::CREATED);
        };
        let (approved, undecided, ()) = tokio::join!(harness.collect(&approved, 30), harness.collect(&undecided, 1), change);
        for answer in [approved, undecided] {
            assert_eq!(answer.code(), code, "{}", answer.text);
            assert!(answer.body.get("token").is_none() && answer.body.get("status").is_none(), "{}", answer.text);
            assert_eq!(answer.headers.contains_key(header::WWW_AUTHENTICATE), answer.status == StatusCode::UNAUTHORIZED);
        }
    }
}

#[tokio::test]
async fn a_token_revoked_while_a_waited_pickup_checks_the_credentials_again_is_not_handed_out() {
    let folder = tempfile::tempdir().unwrap();
    // The secret comes from a command that waits while the file `hold` is there, and says so.
    let script = format!("if [ -e hold ]; then touch held; while [ -e hold ]; do sleep 0.01; done; fi; echo {}", WORKSPACE.1);
    let argv = vec!["sh".to_owned(), "-c".to_owned(), script];
    let source = SecretSource::Command { argv, timeout: std::time::Duration::from_secs(20) };
    let secret = Secret { source, dir: folder.path().to_owned() };
    let mut harness = Harness::new();
    let state_dir = tempfile::tempdir().unwrap();
    let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(PUBLIC_URL).unwrap());
    let clock = harness.clock.clone();
    let service = Service::new(Store::open(state_dir.path()).unwrap(), Arc::new(Memory::new()), sessions)
        .with_clients(Clients::new([("workspace".to_owned(), secret)].into()))
        .with_clock(Arc::new(move || *clock.lock().unwrap()));
    harness.service = Arc::new(service);
    harness.router = router(harness.service.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    let revoke = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        std::fs::write(folder.path().join("hold"), "").unwrap();
        let approved = harness.approve(&pickup, &alice, &proposed).await;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !folder.path().join("held").exists() {
            assert!(tokio::time::Instant::now() < deadline, "the pickup checks the credentials again");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let uri = format!("/api/tokens/{}/revoke", approved.body["token"]["id"].as_str().unwrap());
        assert_eq!(harness.call(Method::POST, &uri, Some(&alice), None).await.status, StatusCode::OK);
        std::fs::remove_file(folder.path().join("hold")).unwrap();
    };
    let (collected, ()) = tokio::join!(harness.collect(&pickup, 30), revoke);
    assert_eq!(collected.body, json!({ "status": "revoked" }), "{}", collected.text);
}

// Signing, step by step.

#[tokio::test]
async fn while_a_token_is_being_signed_its_request_is_pending_to_the_agent_and_a_repeated_submission_waits() {
    let (entered, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    let custody = Arc::new(BarrierCustody {
        inner: Memory::new(),
        sign_calls: AtomicUsize::new(0),
        entered: entered.clone(),
        release: release.clone(),
    });
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), custody.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    let body = pickup.submission(&proposed);
    let answered = AtomicBool::new(false);
    let approve = async {
        let approved = harness.approve(&pickup, &alice, &proposed).await;
        assert_eq!(approved.status, StatusCode::CREATED, "{}", approved.text);
    };
    let again = async {
        entered.notified().await;
        let again = harness.submit_body(&body).await;
        answered.store(true, Ordering::SeqCst);
        assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")), "{}", again.text);
    };
    let look = async {
        // Longer than a service that did not wait would take.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!answered.load(Ordering::SeqCst), "the repeated submission waits for the attempt to end");
        assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
        // The operator has nothing to do about it, so it is not offered to them, and the same approval is not taken twice.
        for query in ["", "?state=all"] {
            assert_eq!(harness.get(&format!("/api/requests{query}"), Some(&alice)).await.body, json!({ "requests": [] }));
        }
        assert_eq!(harness.get(&format!("/api/requests/{}", pickup.id()), Some(&alice)).await.status, StatusCode::NOT_FOUND);
        assert_eq!(harness.approve(&pickup, &alice, &proposed).await.code(), "request-already-decided");
        release.notify_one();
    };
    tokio::join!(approve, again, look);
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_token_that_could_not_be_stored_is_stored_by_the_same_approval_or_the_same_submission_and_signed_once() {
    let custody = Arc::new(FailOnceCustody { inner: Memory::new(), fail_next: AtomicBool::new(false), sign_calls: AtomicUsize::new(0) });
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), custody.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let proposed = release_night("2026-12-16T09:00:00Z");
    let mut edited = proposed.clone();
    edited["label"] = json!("Kynes release night (edited)");
    let (by_operator, by_agent) = (harness.submit_to_collect(&proposed).await, harness.submit_to_collect(&proposed).await);
    harness.fail_storing(true);
    for pickup in [&by_operator, &by_agent] {
        let failed = harness.approve(pickup, &alice, &edited).await;
        assert_eq!((failed.status, failed.code()), (StatusCode::SERVICE_UNAVAILABLE, "token-not-stored"), "{}", failed.text);
        assert!(!failed.text.contains("disk full"), "{}", failed.text);
        // Nobody can have it yet, and only its operator sees that it is to be finished, with what they approved.
        assert_eq!(harness.collect(pickup, 0).await.body, json!({ "status": "pending" }));
        let entry = harness.get(&format!("/api/requests/{}", pickup.id()), Some(&alice)).await;
        assert_eq!((&entry.body["status"], &entry.body["decided-by"]), (&json!("issuing"), &json!("alice")), "{}", entry.text);
        assert_eq!(entry.body["decided-at"], "2026-12-16T08:00:00Z");
        assert_eq!(entry.body["approved"]["label"], edited["label"]);
        assert_eq!(harness.get(&format!("/api/requests/{}", pickup.id()), Some(&bob)).await.status, StatusCode::NOT_FOUND);
    }
    let count = async |session: &Session, query: &str| {
        harness.get(&format!("/api/requests{query}"), Some(session)).await.body["requests"].as_array().unwrap().len()
    };
    assert_eq!((count(&alice, "").await, count(&alice, "?state=all").await), (2, 2));
    assert_eq!((count(&bob, "").await, count(&bob, "?state=all").await), (0, 0));

    // Other content, another operator and a denial change nothing. That comes before anything else that is wrong with the approval: its expiry has
    // passed, its subject or its shape is none, or whoever sends it has no keypair.
    let carol = harness.sign_in("carol").await;
    let with = |field: &str, value: Value| {
        let mut content = edited.clone();
        content[field] = value;
        content
    };
    for (session, content) in [
        (&alice, &proposed),
        (&bob, &edited),
        (&carol, &edited),
        (&alice, &with("expires-at", json!("2026-12-16T07:00:00Z"))),
        (&alice, &with("subject", json!({ "kind": "robot", "id": "x" }))),
        (&alice, &with("grants", json!("none"))),
        (&carol, &with("expires-at", json!("2026-12-16T07:00:00Z"))),
    ] {
        let answer = harness.approve(&by_operator, session, content).await;
        assert_eq!((answer.status, answer.code()), (StatusCode::CONFLICT, "request-already-decided"), "{}", answer.text);
    }
    assert_eq!(harness.deny(&by_operator, &alice).await.code(), "request-already-decided");
    // While storing still fails, both keep answering so.
    assert_eq!(harness.approve(&by_operator, &alice, &edited).await.code(), "token-not-stored");
    let again = harness.submit_body(&by_agent.submission(&proposed)).await;
    assert_eq!((again.status, again.code()), (StatusCode::SERVICE_UNAVAILABLE, "token-not-stored"), "{}", again.text);

    harness.fail_storing(false);
    // One is stored in time, by the agent's submission, and the other after its expiry has passed, by its operator.
    let again = harness.submit_body(&by_agent.submission(&proposed)).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("approved")), "{}", again.text);
    assert_eq!(harness.collect(&by_agent, 0).await.body["status"], "approved");
    harness.advance(time::Duration::hours(2));
    // The approval returns the content as the service showed it.
    let content = harness.get(&format!("/api/requests/{}", by_operator.id()), Some(&alice)).await.body["approved"].clone();
    let stored = harness.approve(&by_operator, &alice, &content).await;
    assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.text);
    assert_eq!((&stored.body["request"]["status"], &stored.body["token"]["state"]), (&json!("approved"), &json!("expired")));
    assert_eq!(harness.collect(&by_operator, 0).await.body, json!({ "status": "expired" }));
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 2, "each was signed once");
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().len(), 2);
}

/// An OpenBao that keeps keys, and takes two seconds of the service's clock to give one back.
struct SlowOpenBao {
    custody: Arc<OpenBao>,
    clock: Arc<Mutex<Option<Arc<Mutex<OffsetDateTime>>>>>,
}

impl SlowOpenBao {
    async fn start() -> SlowOpenBao {
        use axum::extract::State;
        use axum::routing::get;
        type Kept = (Arc<Mutex<Option<Value>>>, Arc<Mutex<Option<Arc<Mutex<OffsetDateTime>>>>>);
        let clock: Arc<Mutex<Option<Arc<Mutex<OffsetDateTime>>>>> = Arc::default();
        let read = async |State((kept, clock)): State<Kept>| {
            if let Some(clock) = &*clock.lock().unwrap() {
                *clock.lock().unwrap() += time::Duration::seconds(2);
            }
            match &*kept.lock().unwrap() {
                Some(key) => (StatusCode::OK, axum::Json(json!({ "data": { "data": key } }))),
                None => (StatusCode::NOT_FOUND, axum::Json(json!({ "errors": [] }))),
            }
        };
        let write = async |State((kept, _)): State<Kept>, axum::Json(body): axum::Json<Value>| {
            *kept.lock().unwrap() = Some(body["data"].clone());
            axum::Json(json!({ "data": {} }))
        };
        let app = axum::Router::new().route("/v1/secret/data/kynes/operators/alice", get(read).post(write));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let app = app.with_state((Arc::default(), clock.clone()));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let connection =
            VaultConnection { address: VaultAddress::parse(&address).unwrap(), namespace: None, ca_file: None, auth: VaultAuth::None };
        let custody = OpenBao::new(connection, KeyCustody { mount: "secret".to_owned(), path_prefix: "kynes".to_owned() });
        SlowOpenBao { custody: Arc::new(custody), clock }
    }
}

/// The shortest lifetime there is, and an OpenBao that takes longer than that to give the key. The lifetime counts from when the key is at hand, or the token would be over before anyone has it.
#[tokio::test]
async fn a_lifetime_counts_from_when_the_key_is_at_hand() {
    let openbao = SlowOpenBao::start().await;
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), openbao.custody.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let key = harness.get("/api/me", Some(&alice)).await.body["public-key"].clone();
    *openbao.clock.lock().unwrap() = Some(harness.clock.clone());
    let mut request = json!({ "label": "Brief", "subject": { "kind": "other", "id": "x" }, "lifetime-seconds": 1 });

    let created = harness.post("/api/tokens", &alice, request.clone()).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let times = |token: &Value| ["issued-at", "expires-at", "state"].map(|field| token[field].as_str().unwrap().to_owned());
    assert_eq!(times(&created.body), ["2026-12-16T08:00:02Z", "2026-12-16T08:00:03Z", "live"]);
    assert_eq!(signed_expiry(&harness, &created.body["token"], &key), Some(datetime!(2026-12-16 08:00:03 UTC)), "as the token has it");

    let pickup = harness.submit_to_collect(&request).await;
    let approved = harness.approve(&pickup, &alice, &request).await;
    assert_eq!(times(&approved.body["token"]), ["2026-12-16T08:00:04Z", "2026-12-16T08:00:05Z", "live"], "{}", approved.text);
    assert_eq!(signed_expiry(&harness, &approved.body["token"]["token"], &key), Some(datetime!(2026-12-16 08:00:05 UTC)));
    assert_eq!(harness.collect(&pickup, 0).await.body["status"], "approved", "the agent gets it while it lasts");

    // A date that passes while the key is fetched signs nothing, and leaves the request to be approved with another.
    request["lifetime-seconds"] = Value::Null;
    request["expires-at"] = json!("2026-12-16T08:00:05Z");
    let pickup = harness.submit_to_collect(&request).await;
    for refused in [harness.approve(&pickup, &alice, &request).await, harness.post("/api/tokens", &alice, request.clone()).await] {
        assert_eq!((refused.status, &refused.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("expires-at")), "{}", refused.text);
    }
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    assert_eq!(harness.get("/api/tokens?state=all", Some(&alice)).await.body["tokens"].as_array().unwrap().len(), 2);
}

/// The agent asked for eight hours. How long the review took, and how long the signed token waited to be stored, are neither added nor taken off.
#[tokio::test]
async fn a_requested_lifetime_counts_from_the_signing_and_not_from_the_submission_or_the_storing() {
    let custody = Arc::new(FailOnceCustody { inner: Memory::new(), fail_next: AtomicBool::new(false), sign_calls: AtomicUsize::new(0) });
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), custody.clone());
    harness.operator_with_keypair("alice").await;
    let mut proposed = release_night("2026-12-17T08:00:00Z");
    proposed["expires-at"] = Value::Null;
    proposed["lifetime-seconds"] = json!(28_800);
    let pickup = harness.submit_to_collect(&proposed).await;
    harness.advance(time::Duration::days(3));
    let alice = harness.sign_in("alice").await;

    // The operator approves the content as the service shows it.
    let uri = format!("/api/requests/{}", pickup.id());
    let requested = harness.get(&uri, Some(&alice)).await.body["requested"].clone();
    assert_eq!((&requested["lifetime-seconds"], &requested["expires-at"]), (&json!(28_800), &Value::Null));
    harness.fail_storing(true);
    assert_eq!(harness.approve(&pickup, &alice, &requested).await.code(), "token-not-stored");
    harness.fail_storing(false);
    harness.advance(time::Duration::hours(5));
    let approved = harness.get(&uri, Some(&alice)).await.body["approved"].clone();
    let stored = harness.approve(&pickup, &alice, &approved).await;
    assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.text);
    let token = &stored.body["token"];
    assert_eq!((&token["issued-at"], &token["expires-at"]), (&json!("2026-12-19T08:00:00Z"), &json!("2026-12-19T16:00:00Z")));
    assert_eq!((&token["lifetime-seconds"], &token["state"]), (&json!(28_800), &json!("live")));
    assert_eq!(stored.body["request"]["approved"]["lifetime-seconds"], 28_800);
    let key = harness.get("/api/me", Some(&alice)).await.body["public-key"].clone();
    assert_eq!(signed_expiry(&harness, &token["token"], &key), Some(datetime!(2026-12-19 16:00 UTC)));
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_request_whose_signing_failed_is_pending_again_for_everyone_who_waits() {
    let custody = Arc::new(FailOnceCustody { inner: Memory::new(), fail_next: AtomicBool::new(true), sign_calls: AtomicUsize::new(0) });
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), custody);
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    assert_eq!(harness.approve(&pickup, &alice, &proposed).await.code(), "custody-unavailable");
    let entry = harness.get(&format!("/api/requests/{}", pickup.id()), Some(&alice)).await;
    assert_eq!((&entry.body["status"], &entry.body["decided-at"]), (&json!("pending"), &Value::Null), "{}", entry.text);
    assert_eq!((&entry.body["decided-by"], &entry.body["approved"]), (&Value::Null, &Value::Null), "{}", entry.text);
    assert_eq!(harness.submit_body(&pickup.submission(&proposed)).await.body["status"], "pending");
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    assert_eq!(harness.approve(&pickup, &alice, &proposed).await.status, StatusCode::CREATED);
}

/// Nothing was signed, but the claim cannot be undone while the database refuses to: the request is closed until the next start, never signed in the meantime, and interrupted then.
#[tokio::test]
async fn a_claim_that_cannot_be_undone_is_interrupted_at_the_next_start() {
    let custody = Arc::new(FailOnceCustody { inner: Memory::new(), fail_next: AtomicBool::new(true), sign_calls: AtomicUsize::new(0) });
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), custody.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    let database = harness.state_dir.path().join(FILE_NAME);
    let refuse =
        "CREATE TRIGGER fail_undo BEFORE UPDATE ON requests WHEN NEW.status = 'pending' BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    rusqlite::Connection::open(&database).unwrap().execute_batch(refuse).unwrap();
    assert_eq!(harness.approve(&pickup, &alice, &proposed).await.code(), "custody-unavailable");
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    assert_eq!(harness.approve(&pickup, &alice, &proposed).await.code(), "request-already-decided");
    // The attempt has ended and left nothing to store, so the same submission is answered instead of waiting for it.
    let body = pickup.submission(&proposed);
    let again = tokio::time::timeout(std::time::Duration::from_secs(5), harness.submit_body(&body));
    let again = again.await.expect("it does not wait");
    assert_eq!((again.status, again.code()), (StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable"), "{}", again.text);
    rusqlite::Connection::open(&database).unwrap().execute_batch("DROP TRIGGER fail_undo;").unwrap();

    let harness = Harness::with_custody(harness.stop(), custody.clone());
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "interrupted" }));
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_token_not_stored_when_the_service_stops_leaves_its_request_interrupted() {
    let custody = Arc::new(FailOnceCustody { inner: Memory::new(), fail_next: AtomicBool::new(false), sign_calls: AtomicUsize::new(0) });
    let harness = Harness::with_custody(tempfile::tempdir().unwrap(), custody.clone());
    let alice = harness.operator_with_keypair("alice").await;
    let proposed = release_night("2026-12-17T08:00:00Z");
    let pickup = harness.submit_to_collect(&proposed).await;
    harness.fail_storing(true);
    assert_eq!(harness.approve(&pickup, &alice, &proposed).await.code(), "token-not-stored");
    harness.fail_storing(false);

    let harness = Harness::with_custody(harness.stop(), custody.clone());
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "interrupted" }));
    let again = harness.submit_body(&pickup.submission(&proposed)).await;
    assert_eq!((again.status, &again.body["status"]), (StatusCode::OK, &json!("interrupted")), "{}", again.text);
    let refused = harness.approve(&pickup, &alice, &proposed).await;
    assert_eq!((refused.status, refused.code()), (StatusCode::CONFLICT, "request-already-decided"), "{}", refused.text);
    // It is decided: only the list of every request has it, for its operator, with what they approved.
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body, json!({ "requests": [] }));
    let all = harness.get("/api/requests?state=all", Some(&alice)).await.body;
    assert_eq!((&all["requests"][0]["status"], &all["requests"][0]["token-id"]), (&json!("interrupted"), &Value::Null), "{all}");
    assert_eq!(all["requests"][0]["approved"]["label"], proposed["label"]);
    assert_eq!(custody.sign_calls.load(Ordering::SeqCst), 1, "it is never signed again");
}
