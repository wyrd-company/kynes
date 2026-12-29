//! What holds for the body of every endpoint that takes one: a voucher's text is refused anywhere but where it is presented, a list is never read as an object, and no error repeats what the body holds.

#[path = "support/harness.rs"]
mod harness;
mod support;

use std::collections::BTreeSet;

use axum::http::{Method, StatusCode};
use harness::{Answer, Harness, Pickup, Session, WORKSPACE, release_night};
use serde_json::{Value, json};

const VOUCHER: &str = "kynes-voucher.Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3";
const SECRET: &str = "Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3";

/// An endpoint, the path of an instance of it, and a body that it accepts, with every field that it can have.
struct Row {
    endpoint: &'static str,
    uri: String,
    body: Value,
}

struct Bench {
    harness: Harness,
    alice: Session,
    rows: Vec<Row>,
}

impl Bench {
    async fn new() -> Bench {
        let harness = Harness::new();
        let alice = harness.operator_with_keypair("alice").await;
        let token = release_night("2026-12-17T08:00:00Z");
        let pending = harness.submit_to_collect(&token).await;
        let grants = json!([{ "name": "merge", "value": "x", "delegable": true }]);
        let terms = |limits: Value| {
            json!({
                "label": "A label", "operator-choice": { "delegable": true }, "grants": grants, "directives": ["A directive"],
                "lifetime-seconds": 60, "limits": limits,
            })
        };
        let with = |mut body: Value, name: &str, value: Value| {
            body[name] = value;
            body
        };
        let created = harness.post("/api/vouchers", &alice, terms(json!({ "max-tokens": 1000 }))).await;
        let presented = json!({
            "kind": "token", "pickup-hash": Pickup::new().hash(), "voucher": created.body["text"], "subject": { "kind": "other", "id": "x" },
            "operator-choice": { "delegable": true }, "grants": grants, "directives": [], "lifetime-seconds": 60,
        });
        let named = with(with(terms(Value::Null), "scope", json!("team")), "name", json!("named"));
        let named = harness.post("/api/templates", &alice, named).await;
        assert_eq!(named.status, StatusCode::CREATED);
        let destination = |new: bool, id_field: &str, label: &str| {
            let mut body = terms(json!({ "valid-for-seconds": 60, "max-tokens": 1 }));
            body["label"] = json!(label);
            if new {
                body["name"] = json!("draft");
                body["scope"] = json!("team");
            } else {
                body[id_field] = named.body["id"].clone();
                body["replaces"] = json!(1);
            }
            body
        };
        let proposal = |new| {
            let mut body = destination(new, "revises", "A proposal");
            body["kind"] = json!("template");
            body["requested-by"] = json!({ "kind": "other", "id": "proposer" });
            body
        };
        let row = |endpoint: &'static str, body: Value| {
            let id = if endpoint.contains("requests") { pending.id() } else { "0".repeat(32) };
            Row { endpoint, uri: endpoint.split_once(' ').unwrap().1.replace("{id}", &id), body }
        };
        let requested = json!({
            "kind": "voucher", "pickup-hash": Pickup::new().hash(), "voucher-hash": "1".repeat(64),
            "template": "named", "requested-by": { "kind": "other", "id": "requester" },
            "label": "Voucher request", "operator-choice": { "delegable": true }, "grants": grants, "directives": ["A directive"],
            "lifetime-seconds": 60, "limits": { "max-tokens": 2, "valid-for-seconds": 60 },
        });
        let submitted = harness.submit_body(&requested).await;
        assert_eq!(submitted.status, StatusCode::CREATED);
        let voucher_approval = Row {
            endpoint: "POST /api/requests/{id}/approve",
            uri: format!("/api/requests/{}/approve", submitted.body["id"].as_str().unwrap()),
            body: terms(json!({ "valid-for-seconds": 60, "max-tokens": 2 })),
        };
        let requested = with(with(requested, "pickup-hash", json!(Pickup::new().hash())), "voucher-hash", json!("2".repeat(64)));
        let mut rows = vec![
            row("POST /api/agent/requests", Pickup::new().submission(&token)),
            row("POST /api/agent/requests", with(Pickup::new().submission(&token), "template", json!("named"))),
            row("POST /api/agent/requests", presented),
            row("POST /api/agent/requests", requested),
            row("POST /api/agent/requests/{id}/pickup", json!({ "pickup-secret": "not it", "wait-seconds": 0 })),
            row("POST /api/agent/enroll", json!({ "label": "build-box" })),
            row("POST /auth/logout", json!({})),
            row("POST /api/key", json!({})),
            row("POST /api/tokens", token.clone()),
            row("POST /api/tokens/preview", token.clone()),
            row("POST /api/tokens/{id}/revoke", json!({})),
            row("POST /api/requests/{id}/approve", token.clone()),
            voucher_approval,
            row("POST /api/requests/{id}/deny", json!({})),
            row("POST /api/templates", with(with(terms(json!({ "max-tokens": 1 })), "scope", json!("team")), "name", json!("release"))),
            row("DELETE /api/templates/{id}", json!({})),
            row("POST /api/templates/{id}/revisions", with(terms(json!({ "valid-for-seconds": 60 })), "replaces", json!(1))),
            row("POST /api/vouchers", terms(json!({ "valid-for-seconds": 60, "max-tokens": 1 }))),
            row("POST /api/vouchers/preview", terms(json!({ "expires-at": "2026-12-17T08:00:00Z" }))),
            row("POST /api/vouchers/{id}/cancel", json!({ "revoke-tokens": true })),
            row("PUT /api/grant-names", json!({ "names": ["merge"] })),
            row(
                "POST /api/client-cas",
                json!({ "label": "Tools", "public-key": WORKSPACE.identity().line(), "allowed-principals": ["tools", "build-box"] }),
            ),
            // Nothing answers there.
            row("POST /api/client-cas", json!({ "label": "Tools", "url": "http://127.0.0.1:1/ca.pub" })),
            row("DELETE /api/client-cas/{id}", json!({})),
            row("POST /api/client-cas/{id}/refresh", json!({})),
            row("POST /api/client-keys/{id}/approve", json!({ "label": "build-box" })),
            row("POST /api/client-keys/{id}/reject", json!({})),
            row("POST /api/client-keys/{id}/revoke", json!({})),
        ];
        for new in [true, false] {
            let body = proposal(new);
            let pending = harness.submit_to_collect(&body).await;
            rows.push(row("POST /api/agent/requests", Pickup::new().submission(&body)));
            rows.push(Row {
                endpoint: "POST /api/requests/{id}/approve",
                uri: format!("/api/requests/{}/approve", pending.id()),
                body: destination(new, "id", "An approval"),
            });
        }
        let endpoints: BTreeSet<String> = rows.iter().map(|row| row.endpoint.to_owned()).collect();
        assert_eq!(endpoints, harness.openapi.endpoints_with_a_body(), "a new endpoint needs a row here");
        Bench { harness, alice, rows }
    }

    async fn send(&self, row: &Row, body: &Value) -> Answer {
        let method: Method = row.endpoint.split_once(' ').unwrap().0.parse().unwrap();
        match row.uri.starts_with("/api/agent/") {
            true => self.harness.agent_call(method, &row.uri, Some(&WORKSPACE), Some(body.clone())).await,
            false => self.harness.call(method, &row.uri, Some(&self.alice), Some(body.clone())).await,
        }
    }
}

/// Every place in `value` below its top: where it is as the interface names it, and as a JSON pointer.
fn places(value: &Value, name: &str, pointer: &str) -> Vec<(String, String)> {
    let below: Vec<(String, String, &Value)> = match value {
        Value::Object(fields) => {
            let named = |field: &str| if name.is_empty() { field.to_owned() } else { format!("{name}.{field}") };
            fields.iter().map(|(field, value)| (named(field), format!("{pointer}/{field}"), value)).collect()
        }
        Value::Array(items) => {
            items.iter().enumerate().map(|(index, value)| (format!("{name}[{index}]"), format!("{pointer}/{index}"), value)).collect()
        }
        _ => return Vec::new(),
    };
    below
        .into_iter()
        .flat_map(|(name, pointer, value)| [vec![(name.clone(), pointer.clone())], places(value, &name, &pointer)].concat())
        .collect()
}

fn refusal(answer: &Answer) -> (u16, &str, Option<&str>) {
    (answer.status.as_u16(), answer.code(), answer.body["field"].as_str())
}

/// Whether it is whole, inside another text, cut short, in a value or in a name, and also where the endpoint takes no input.
#[tokio::test]
async fn a_voucher_in_any_field_but_the_one_that_presents_it_is_refused_by_that_field_and_nothing_is_stored() {
    let bench = Bench::new().await;
    let before = bench.harness.database_text();
    let within = format!("Use {VOUCHER}, please");
    for row in &bench.rows {
        let mut tried = 0;
        let mut refused = async |body: Value, field: Option<&str>| {
            let answer = bench.send(row, &body).await;
            assert_eq!(refusal(&answer), (422, "invalid-request", field), "{} {body}: {}", row.endpoint, answer.text);
            assert!(!answer.text.contains("Ab3-_"), "{}", answer.text);
            tried += 1;
        };
        for (name, pointer) in places(&row.body, "", "").into_iter().filter(|(name, _)| name != "voucher") {
            for text in [VOUCHER, &within, &VOUCHER[..VOUCHER.len() - 5]] {
                let mut body = row.body.clone();
                *body.pointer_mut(&pointer).unwrap() = json!(text);
                refused(body, Some(&name)).await;
            }
        }
        // In fields that the endpoint does not have, and in a name, where the object that has it is named.
        let with = |name: &str, value: Value| {
            let mut body = row.body.clone();
            body[name] = value;
            body
        };
        refused(with("note", json!(VOUCHER)), Some("note")).await;
        refused(with("note", json!({ "more": [1, { "text": VOUCHER }] })), Some("note.more[1].text")).await;
        refused(with("note", json!({ VOUCHER: 1 })), Some("note")).await;
        refused(with(VOUCHER, json!(1)), None).await;
        refused(json!([VOUCHER]), None).await;
        assert!(tried >= 5, "{}", row.endpoint);
    }
    assert_eq!(bench.harness.database_text(), before);
    assert!(!before.contains(SECRET));
    // What is no voucher is let through, such as the name of a file that holds one.
    for fine in ["Read it from kynes-voucher.txt", "A voucher is written kynes-voucher.<secret>"] {
        let mut body = release_night("2026-12-17T08:00:00Z");
        body["directives"] = json!([fine]);
        assert_eq!(bench.harness.post("/api/tokens", &bench.alice, body).await.status, StatusCode::CREATED);
    }
}

#[tokio::test]
async fn a_list_is_never_read_as_an_object() {
    let bench = Bench::new().await;
    let before = bench.harness.database_text();
    let as_list = |object: &Value| Value::Array(object.as_object().unwrap().values().cloned().collect());
    for row in bench.rows.iter().filter(|row| row.body != json!({})) {
        let answer = bench.send(row, &as_list(&row.body)).await;
        assert_eq!(refusal(&answer), (422, "invalid-request", None), "{}: {}", row.endpoint, answer.text);
        for (name, pointer) in places(&row.body, "", "") {
            let mut body = row.body.clone();
            let place = body.pointer_mut(&pointer).unwrap();
            if place.is_object() {
                *place = as_list(place);
                let answer = bench.send(row, &body).await;
                assert_eq!(refusal(&answer), (422, "invalid-request", Some(name.as_str())), "{} {body}: {}", row.endpoint, answer.text);
            }
        }
    }
    assert_eq!(bench.harness.database_text(), before);
}

#[tokio::test]
async fn no_error_repeats_what_the_body_holds() {
    const SENT: &str = "What-The-Caller-Sent";
    let bench = Bench::new().await;
    let mut errors = 0;
    for row in bench.rows.iter().filter(|row| row.body != json!({})) {
        let mut bodies = vec![json!([SENT]), json!(SENT), json!({ SENT: SENT })];
        for (_, pointer) in places(&row.body, "", "") {
            for wrong in [json!(SENT), json!([SENT]), json!({ SENT: SENT }), json!([[SENT]]), json!(format!("{SENT}, expected a {SENT}"))] {
                let mut body = row.body.clone();
                *body.pointer_mut(&pointer).unwrap() = wrong;
                bodies.push(body);
            }
        }
        let mut unknown = row.body.clone();
        unknown[SENT] = json!(1);
        bodies.push(unknown);
        for body in bodies {
            let answer = bench.send(row, &body).await;
            if answer.status.is_client_error() {
                assert!(!answer.text.contains("What-The"), "{} {body}: {}", row.endpoint, answer.text);
                assert!(!answer.body["message"].as_str().unwrap().is_empty());
                errors += 1;
            }
        }
    }
    assert!(errors > 200, "{errors}");
    // What is wrong is still said, in words that help.
    let message = async |field: &str, value: Value| {
        let mut body = release_night("2026-12-17T08:00:00Z");
        body[field] = value;
        bench.harness.post("/api/tokens", &bench.alice, body).await.body["message"].as_str().unwrap().to_owned()
    };
    assert_eq!(message("label", json!(5)).await, "expected a string");
    assert!(message("lable", json!("x")).await.starts_with("there is no such field: expected one of `label`, `subject`"));
    assert!(message("subject", json!({ "kind": "person", "id": "x" })).await.contains("use t3-thread, dagu-workflow, dagu-run or other"));
    assert_eq!(message("subject", json!({ "kind": "other" })).await, "missing field `id`");
}

/// Where a voucher is no part of a body: nothing about it is stored, and no answer repeats it.
#[tokio::test]
async fn a_voucher_in_a_path_a_query_or_a_proof_is_not_repeated() {
    let bench = Bench::new().await;
    let before = bench.harness.database_text();
    let mut tried = 0;
    let mut quiet = |answer: Answer, statuses: &[u16]| {
        assert!(statuses.contains(&answer.status.as_u16()), "{} {}", answer.status, answer.text);
        assert!(!answer.text.contains("Ab3-_"), "{}", answer.text);
        tried += 1;
    };
    for endpoint in bench.harness.openapi.endpoints() {
        let (method, path) = endpoint.split_once(' ').unwrap();
        let method: Method = method.parse().unwrap();
        let body = (method != Method::GET).then(|| json!({}));
        for uri in [path.replace("{id}", VOUCHER).replace("{operator}", VOUCHER), format!("{}?state={VOUCHER}", path.replace("{id}", "x"))]
        {
            if !uri.contains(VOUCHER) || (uri.contains('?') && method != Method::GET) || path.starts_with("/auth/") {
                continue;
            }
            let answer = match path.starts_with("/api/agent/") {
                true => bench.harness.agent_call(method.clone(), &uri, Some(&WORKSPACE), body.clone()).await,
                false => bench.harness.call(method.clone(), &uri, Some(&bench.alice), body.clone()).await,
            };
            quiet(answer, &[200, 400, 404, 409, 422]);
        }
    }
    for header in ["kynes-timestamp", "kynes-nonce", "kynes-signature", "authorization"] {
        let request = axum::http::Request::post("/api/agent/requests").header(header, VOUCHER).body("{}".into()).unwrap();
        quiet(bench.harness.send(request, None).await, &[401]);
    }
    assert!(tried > 15, "{tried}");
    assert_eq!(bench.harness.database_text(), before);
}
