//! Templates and their revisions through the HTTP interface, held to `docs/specifications/http-api.openapi.yml` as `api.rs` is.

#[path = "support/harness.rs"]
mod harness;
mod support;

use std::collections::BTreeSet;

use axum::http::{Method, StatusCode};
use harness::*;
use kynes::server::store::FILE_NAME;
use serde_json::{Value, json};

/// The content of a template that merges and releases, with the repository to release left blank.
fn release() -> Value {
    json!({
        "label": "Kynes release",
        "operator-choice": { "delegable": true },
        "grants": [
            { "name": "merge", "value": "wyrd-company/kynes", "delegable": true },
            { "name": "release", "value": null, "delegable": false }
        ],
        "directives": ["Do not merge until CI is green"],
        "lifetime-seconds": 28_800,
        "limits": { "valid-for-seconds": 86_400, "max-tokens": 5 }
    })
}

/// `base` with one more or one other field.
fn with(base: &Value, field: &str, value: Value) -> Value {
    let mut content = base.clone();
    content[field] = value;
    content
}

fn labelled(label: &str) -> Value {
    with(&release(), "label", json!(label))
}

impl Harness {
    async fn create(&self, session: &Session, scope: &str, name: &str, content: &Value) -> Answer {
        self.post("/api/templates", session, with(&with(content, "scope", json!(scope)), "name", json!(name))).await
    }

    /// Creates a template and returns its id.
    async fn created(&self, session: &Session, scope: &str, name: &str, content: &Value) -> String {
        let answer = self.create(session, scope, name, content).await;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        answer.body["id"].as_str().unwrap().to_owned()
    }

    async fn revise(&self, session: &Session, id: &str, replaces: i64, content: &Value) -> Answer {
        self.post(&format!("/api/templates/{id}/revisions"), session, with(content, "replaces", json!(replaces))).await
    }

    async fn delete(&self, session: &Session, id: &str) -> Answer {
        self.call(Method::DELETE, &format!("/api/templates/{id}"), Some(session), None).await
    }

    async fn template(&self, session: &Session, id: &str) -> Answer {
        self.get(&format!("/api/templates/{id}"), Some(session)).await
    }

    async fn revisions(&self, session: &Session, id: &str) -> Vec<Value> {
        let answer = self.get(&format!("/api/templates/{id}/revisions"), Some(session)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        answer.body["revisions"].as_array().unwrap().clone()
    }

    /// The name of each template that is listed, written as the interface does.
    async fn listed(&self, session: &Session) -> Vec<String> {
        let answer = self.get("/api/templates", Some(session)).await;
        let name = |entry: &Value| {
            let owner = if entry["scope"] == "personal" { format!("{}/", entry["revised-by"].as_str().unwrap()) } else { String::new() };
            format!("{owner}{}", entry["name"].as_str().unwrap())
        };
        answer.body["templates"].as_array().unwrap().iter().map(name).collect()
    }
}

/// The content of a template or a revision as it was returned, to compare or to send again.
fn content(entry: &Value) -> Value {
    let fields = ["label", "operator-choice", "grants", "directives", "lifetime-seconds", "limits"];
    Value::Object(fields.map(|field| (field.to_owned(), entry[field].clone())).into_iter().collect())
}

#[track_caller]
fn assert_refused(answer: &Answer, status: StatusCode, code: &str) {
    assert_eq!((answer.status, answer.code()), (status, code), "{}", answer.text);
}

const CONFLICT: StatusCode = StatusCode::CONFLICT;
const NOT_FOUND: StatusCode = StatusCode::NOT_FOUND;

#[tokio::test]
async fn an_operator_keeps_personal_and_team_templates_without_a_keypair() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    for (scope, name) in [("team", "release"), ("personal", "release"), ("personal", "a-1")] {
        let created = harness.create(&alice, scope, name, &release()).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
        let head = ["scope", "name", "revision", "revised-by", "revised-at", "request-id"].map(|field| created.body[field].clone());
        assert_eq!(json!(head), json!([scope, name, 1, "alice", "2026-12-16T08:00:00Z", null]));
        assert_eq!(content(&created.body), release());
        let id = created.body["id"].as_str().unwrap();
        assert_eq!(harness.template(&alice, id).await.body, created.body);
    }
    assert_eq!(harness.listed(&alice).await, ["alice/a-1", "release", "alice/release"]);

    // What is left out is none, and each is then returned as that.
    let least = harness.create(&alice, "team", "least", &json!({ "label": "Least" })).await;
    let none =
        json!({ "label": "Least", "operator-choice": null, "grants": [], "directives": [], "lifetime-seconds": null, "limits": null });
    assert_eq!(content(&least.body), none);
}

#[tokio::test]
async fn a_revision_is_added_as_the_current_one_and_changes_no_earlier_one() {
    let harness = Harness::new();
    let (alice, bob) = (harness.sign_in("alice").await, harness.sign_in("bob").await);
    let id = harness.created(&alice, "team", "release", &release()).await;
    let first = harness.revisions(&alice, &id).await;

    // Any operator revises a team template. The content is whole: what is left out is gone.
    harness.advance(time::Duration::minutes(1));
    let second = harness.revise(&bob, &id, 1, &json!({ "label": "Narrow" })).await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.text);
    let head = ["id", "scope", "name", "revision", "revised-by", "revised-at"].map(|field| second.body[field].clone());
    assert_eq!(json!(head), json!([id, "team", "release", 2, "bob", "2026-12-16T08:01:00Z"]));
    assert_eq!((&second.body["grants"], &second.body["limits"]), (&json!([]), &Value::Null));
    for session in [&alice, &bob] {
        assert_eq!(harness.template(session, &id).await.body, second.body);
        assert_eq!(harness.get("/api/templates", Some(session)).await.body, json!({ "templates": [second.body] }));
    }

    // An earlier one is restored by adding what the interface returned for it.
    let restored = harness.revise(&alice, &id, 2, &content(&first[0])).await;
    assert_eq!((restored.status, &restored.body["revision"]), (StatusCode::CREATED, &json!(3)), "{}", restored.text);
    let all = harness.revisions(&bob, &id).await;
    assert_eq!(all.iter().map(|entry| entry["revision"].as_i64().unwrap()).collect::<Vec<_>>(), [3, 2, 1]);
    assert_eq!((content(&all[0]), &all[2]), (release(), &first[0]));
}

#[tokio::test]
async fn of_two_revisions_written_from_the_same_one_the_second_is_refused_until_it_replaces_the_first() {
    let harness = Harness::new();
    let (alice, bob, carol) = (harness.sign_in("alice").await, harness.sign_in("bob").await, harness.sign_in("carol").await);
    let id = harness.created(&alice, "team", "release", &release()).await;
    assert_eq!(harness.revise(&alice, &id, 1, &labelled("Alice's")).await.status, StatusCode::CREATED);

    let refused = harness.revise(&bob, &id, 1, &labelled("Bob's")).await;
    assert_refused(&refused, CONFLICT, "template-changed");
    assert!(refused.body["message"].as_str().unwrap().contains("alice saved revision 2"), "{}", refused.text);
    // A third one comes before bob has decided, so what he saw is again not the current one.
    assert_eq!(harness.revise(&carol, &id, 2, &labelled("Carol's")).await.status, StatusCode::CREATED);
    assert_refused(&harness.revise(&bob, &id, 2, &labelled("Bob's")).await, CONFLICT, "template-changed");
    // Restoring the content bob started from is a change he has not seen too, and restoring is itself such a change.
    assert_eq!(harness.revise(&carol, &id, 3, &release()).await.status, StatusCode::CREATED);
    assert_refused(&harness.revise(&bob, &id, 1, &release()).await, CONFLICT, "template-changed");
    // The answer to a revision was lost, and it is sent again.
    assert_refused(&harness.revise(&carol, &id, 3, &release()).await, CONFLICT, "template-changed");
    for never_current in [0, -1, 5] {
        // The document lets it be sent, since the answer to it is about the template and not about the request.
        let sent = with(&release(), "replaces", json!(never_current));
        harness.openapi.validate(&harness.openapi.schema("NewTemplateRevision"), &sent).unwrap();
        assert_refused(&harness.revise(&bob, &id, never_current, &release()).await, CONFLICT, "template-changed");
    }
    assert_eq!(harness.revisions(&bob, &id).await.len(), 4, "nothing refused was added");
    let saved = harness.revise(&bob, &id, 4, &labelled("Bob's")).await;
    assert_eq!((saved.status, &saved.body["revision"], &saved.body["label"]), (StatusCode::CREATED, &json!(5), &json!("Bob's")));
}

#[tokio::test]
async fn of_changes_sent_at_the_same_moment_one_is_made() {
    let harness = Harness::new();
    let (alice, bob) = (harness.sign_in("alice").await, harness.sign_in("bob").await);
    let outcomes = |answers: Vec<Answer>| {
        let mut statuses: Vec<u16> = answers.iter().map(|answer| answer.status.as_u16()).collect();
        statuses.sort_unstable();
        statuses
    };
    let once = |status: u16, others: u16| [vec![status], vec![others; 15]].concat();
    let of = |number: usize| if number.is_multiple_of(2) { &alice } else { &bob };

    let contents: Vec<Value> = (0..16).map(|number| labelled(&format!("Number {number}"))).collect();
    let created =
        at_once(contents.iter().enumerate().map(|(number, content)| harness.create(of(number), "team", "release", content))).await;
    let id = created.iter().find(|answer| answer.status == StatusCode::CREATED).unwrap().body["id"].as_str().unwrap().to_owned();
    assert_eq!(outcomes(created), once(201, 409));

    let revised = at_once(contents.iter().enumerate().map(|(number, content)| harness.revise(of(number), &id, 1, content))).await;
    let kept = revised.iter().find(|answer| answer.status == StatusCode::CREATED).unwrap().body.clone();
    assert_eq!(outcomes(revised), once(201, 409));
    assert_eq!((harness.template(&alice, &id).await.body, harness.revisions(&alice, &id).await.len()), (kept, 2));

    // A deletion and revisions: each revision is either added before it or finds nothing.
    let deletions = at_once((0..16).map(|number| harness.delete(of(number), &id)));
    let content = release();
    let (deleted, revised) = tokio::join!(deletions, harness.revise(&bob, &id, 2, &content));
    assert_eq!(outcomes(deleted), {
        let mut expected = once(204, 404);
        expected.sort_unstable();
        expected
    });
    assert!([StatusCode::CREATED, NOT_FOUND].contains(&revised.status), "{}", revised.text);
    assert_eq!(harness.template(&alice, &id).await.status, NOT_FOUND);
}

/// Runs all of `calls` at once.
async fn at_once<T>(calls: impl Iterator<Item = impl Future<Output = T>>) -> Vec<T> {
    let mut calls: Vec<_> = calls.map(Box::pin).collect();
    let mut done: Vec<Option<T>> = calls.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        for (call, done) in calls.iter_mut().zip(&mut done).filter(|(_, done)| done.is_none()) {
            if let std::task::Poll::Ready(value) = call.as_mut().poll(context) {
                *done = Some(value);
            }
        }
        if done.iter().all(Option::is_some) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
    })
    .await;
    done.into_iter().flatten().collect()
}

#[tokio::test]
async fn deleting_removes_the_revisions_and_what_was_written_for_it_never_reaches_a_later_one_of_the_same_name() {
    let harness = Harness::new();
    let (alice, bob) = (harness.sign_in("alice").await, harness.sign_in("bob").await);
    let id = harness.created(&alice, "team", "release", &labelled("The first of this name")).await;
    assert_eq!(harness.revise(&alice, &id, 1, &labelled("The first, revised")).await.status, StatusCode::CREATED);
    let deleted = harness.delete(&bob, &id).await;
    assert_eq!((deleted.status, deleted.text.as_str()), (StatusCode::NO_CONTENT, ""), "any operator deletes a team template");
    assert!(!harness.database_text().contains("The first"), "its revisions are gone");

    let later = harness.created(&bob, "team", "release", &release()).await;
    assert_ne!(later, id);
    assert_refused(&harness.delete(&alice, &id).await, NOT_FOUND, "not-found");
    for replaces in [1, 2] {
        assert_refused(&harness.revise(&alice, &id, replaces, &labelled("For the first")).await, NOT_FOUND, "not-found");
    }
    assert_refused(&harness.template(&alice, &id).await, NOT_FOUND, "not-found");
    assert_refused(&harness.get(&format!("/api/templates/{id}/revisions"), Some(&alice)).await, NOT_FOUND, "not-found");
    let kept = harness.revisions(&alice, &later).await;
    assert_eq!((kept.len(), content(&kept[0])), (1, release()));
    // Saving it as a new one says that the name is in use.
    assert_refused(&harness.create(&alice, "team", "release", &labelled("For the first")).await, CONFLICT, "template-name-in-use");
}

#[tokio::test]
async fn a_revision_or_a_deletion_changes_no_token_and_no_pending_request() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let id = harness.created(&alice, "team", "release", &release()).await;
    let mut request = harness.template(&alice, &id).await.body;
    request = json!({
        "label": request["label"], "subject": { "kind": "other", "id": "x" }, "operator-choice": request["operator-choice"],
        "grants": [request["grants"][0]], "directives": request["directives"], "lifetime-seconds": request["lifetime-seconds"],
    });
    let token = harness.post("/api/tokens", &alice, request.clone()).await;
    assert_eq!(token.status, StatusCode::CREATED, "{}", token.text);
    let pickup = harness.submit_to_collect(&request).await;
    let uris = [format!("/api/tokens/{}", token.body["id"].as_str().unwrap()), format!("/api/requests/{}", pickup.id())];
    let before = [harness.get(&uris[0], Some(&alice)).await.body, harness.get(&uris[1], Some(&alice)).await.body];

    assert_eq!(harness.revise(&alice, &id, 1, &json!({ "label": "Nothing left" })).await.status, StatusCode::CREATED);
    assert_eq!(harness.delete(&alice, &id).await.status, StatusCode::NO_CONTENT);
    assert_eq!([harness.get(&uris[0], Some(&alice)).await.body, harness.get(&uris[1], Some(&alice)).await.body], before);
}

// What a second operator learns.

#[tokio::test]
async fn another_operator_s_personal_template_is_answered_as_one_that_does_not_exist() {
    let harness = Harness::new();
    let (alice, bob) = (harness.sign_in("alice").await, harness.sign_in("bob").await);
    let id = harness.created(&alice, "personal", "hidden-name", &labelled("Hidden label")).await;
    assert_eq!(harness.revise(&alice, &id, 1, &labelled("Hidden label")).await.status, StatusCode::CREATED);
    let before = harness.revisions(&alice, &id).await;

    // Every route that names a template, with bodies that conform and ones that do not.
    let unknown = "0123456789abcdef0123456789abcdef";
    let routes: BTreeSet<String> = harness.openapi.endpoints().into_iter().filter(|route| route.contains("/templates/{id}")).collect();
    assert_eq!(routes.len(), 4, "{routes:?}");
    let revision = |replaces: i64| with(&release(), "replaces", json!(replaces));
    let bodies = [None, Some(json!({})), Some(revision(1)), Some(revision(2)), Some(with(&revision(2), "label", json!("")))];
    for route in &routes {
        let (method, path) = route.split_once(' ').unwrap();
        for body in bodies.iter().filter(|body| method != "GET" || body.is_none()) {
            let ask = async |id: &str| {
                let answer = harness.call(method.parse().unwrap(), &path.replace("{id}", id), Some(&bob), body.clone()).await;
                // Only a revision takes a body, and what is wrong with that is said whether or not there is such a template.
                let conforms = method != "POST" || body.as_ref().is_some_and(|body| !body["label"].as_str().unwrap_or("").is_empty());
                let expected = match (conforms, body) {
                    (true, _) => StatusCode::NOT_FOUND,
                    (false, None) => StatusCode::BAD_REQUEST,
                    (false, Some(_)) => StatusCode::UNPROCESSABLE_ENTITY,
                };
                assert_eq!(answer.status, expected, "{route} {body:?}: {}", answer.text);
                (answer.status, format!("{:?}", answer.headers), answer.text)
            };
            assert_eq!(ask(&id).await, ask(unknown).await, "{route} {body:?}");
        }
    }
    assert_eq!(harness.revisions(&alice, &id).await, before, "and nothing was changed");

    // Its name is free for others, also for the team, and its owner's name is in use for the owner alone.
    assert_eq!(harness.listed(&bob).await, [] as [String; 0]);
    let bobs = harness.created(&bob, "personal", "hidden-name", &release()).await;
    let teams = harness.created(&bob, "team", "hidden-name", &release()).await;
    assert_refused(&harness.create(&alice, "personal", "hidden-name", &release()).await, CONFLICT, "template-name-in-use");
    assert_eq!(harness.listed(&bob).await, ["hidden-name", "bob/hidden-name"]);
    assert_eq!(harness.listed(&alice).await, ["hidden-name", "alice/hidden-name"]);
    assert_eq!(BTreeSet::from([&id, &bobs, &teams]).len(), 3);
}

#[tokio::test]
async fn no_answer_to_anyone_else_holds_a_personal_template() {
    let harness = Harness::new();
    let (alice, bob) = (harness.operator_with_keypair("alice").await, harness.operator_with_keypair("bob").await);
    let hidden = with(&labelled("Hidden label"), "directives", json!(["Hidden directive"]));
    let id = harness.created(&alice, "personal", "hidden-name", &hidden).await;
    let mut asked = 0;
    for endpoint in harness.openapi.endpoints().iter().filter(|endpoint| endpoint.starts_with("GET /api/")) {
        let uri = endpoint.strip_prefix("GET ").unwrap().replace("{operator}", "alice").replace("{id}", &id);
        for query in ["", "?state=all"] {
            let answer = harness.get(&format!("{uri}{query}"), Some(&bob)).await;
            assert!(!answer.text.to_lowercase().contains("hidden") && !answer.text.contains(&id), "{uri}: {}", answer.text);
            asked += 1;
        }
    }
    assert!(asked >= 24, "{asked}");
    let agent = harness.agent_call(Method::GET, "/api/agent/templates", Some(&basic(WORKSPACE)), None).await;
    assert!(!agent.text.to_lowercase().contains("hidden"), "{}", agent.text);
}

#[tokio::test]
async fn both_of_two_operators_read_and_change_a_team_template() {
    let harness = Harness::new();
    let (alice, bob) = (harness.sign_in("alice").await, harness.sign_in("bob").await);
    let id = harness.created(&alice, "team", "release", &release()).await;
    for (replaces, session) in [(1, &bob), (2, &alice), (3, &bob)] {
        assert_eq!(harness.template(session, &id).await.body["revision"], replaces);
        assert_eq!(harness.revise(session, &id, replaces, &release()).await.status, StatusCode::CREATED);
    }
    let authors: Vec<Value> = harness.revisions(&alice, &id).await.iter().map(|entry| entry["revised-by"].clone()).collect();
    assert_eq!(authors, ["bob", "alice", "bob", "alice"]);
    assert_eq!(harness.delete(&bob, &id).await.status, StatusCode::NO_CONTENT);
    assert_eq!(harness.template(&alice, &id).await.status, NOT_FOUND);
}

// What a template holds.

#[tokio::test]
async fn a_template_that_does_not_conform_is_answered_422_with_the_field_and_not_stored() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let id = harness.created(&alice, "team", "kept", &release()).await;
    let grant = |name: &str, value: Value| json!({ "name": name, "value": value, "delegable": false });
    let limits = |limits: Value| with(&release(), "limits", limits);
    let cases = [
        (with(&release(), "label", json!("")), "label"),
        (with(&release(), "label", json!("x".repeat(201))), "label"),
        (with(&release(), "grants", json!([grant("Merge", Value::Null)])), "grants[0].name"),
        (with(&release(), "grants", json!([grant("operator", Value::Null)])), "grants[0]"),
        (with(&release(), "grants", json!([grant("merge", json!(""))])), "grants[0].value"),
        (with(&release(), "grants", json!([{ "name": "merge", "delegable": false }])), "grants[0].value"),
        (with(&release(), "grants", json!([grant("merge", json!("a")), grant("merge", json!("a"))])), "grants[1]"),
        (with(&release(), "directives", json!([""])), "directives[0]"),
        (with(&release(), "lifetime-seconds", json!(0)), "lifetime-seconds"),
        (with(&release(), "lifetime-seconds", json!(300_000_000_000_i64)), "lifetime-seconds"),
        (with(&release(), "expires-at", json!("2026-12-17T08:00:00Z")), "expires-at"),
        (with(&release(), "subject", json!({ "kind": "other", "id": "x" })), "subject"),
        (limits(json!({})), "limits"),
        (limits(json!({ "valid-for-seconds": null, "max-tokens": null })), "limits"),
        (limits(json!({ "max-tokens": 0 })), "limits.max-tokens"),
        (limits(json!({ "valid-for-seconds": -1 })), "limits.valid-for-seconds"),
        (limits(json!({ "valid-for-seconds": 1.5 })), "limits.valid-for-seconds"),
        (limits(json!({ "expires-at": "2026-12-17T08:00:00Z", "max-tokens": 1 })), "limits.expires-at"),
        (limits(json!({ "tokens": 1 })), "limits.tokens"),
        (json!({ "grants": [] }), "label"),
    ];
    for (content, field) in &cases {
        for answer in [harness.create(&alice, "team", "refused", content).await, harness.revise(&alice, &id, 1, content).await] {
            assert_refused(&answer, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
            assert_eq!(answer.body["field"], *field, "{content}: {}", answer.text);
        }
    }
    for (scope, name, field) in [("team", "Release", "name"), ("team", "", "name"), ("team", "alice/x", "name"), ("everyone", "x", "scope")]
    {
        let answer = harness.create(&alice, scope, name, &release()).await;
        assert_eq!((answer.status, &answer.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!(field)), "{}", answer.text);
    }
    for (uri, content, field) in [
        ("/api/templates".to_owned(), with(&release(), "name", json!("x")), "scope"),
        (format!("/api/templates/{id}/revisions"), release(), "replaces"),
        (format!("/api/templates/{id}/revisions"), with(&with(&release(), "replaces", json!(1)), "name", json!("other")), "name"),
    ] {
        let answer = harness.post(&uri, &alice, content).await;
        assert_eq!((answer.status, &answer.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!(field)), "{}", answer.text);
    }
    assert_eq!((harness.listed(&alice).await, harness.revisions(&alice, &id).await.len()), (vec!["kept".to_owned()], 1));
}

#[tokio::test]
async fn blanks_of_the_same_name_repeat_and_keep_their_order() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let grants = json!([
        { "name": "merge", "value": null, "delegable": true },
        { "name": "merge", "value": "0", "delegable": true },
        { "name": "merge", "value": null, "delegable": false },
    ]);
    let created = harness.create(&alice, "personal", "merges", &with(&release(), "grants", grants.clone())).await;
    assert_eq!((created.status, &created.body["grants"]), (StatusCode::CREATED, &grants), "{}", created.text);
}

// Upgrading.

#[tokio::test]
async fn a_database_of_schema_version_3_is_upgraded_and_its_requests_go_on() {
    let state_dir = tempfile::tempdir().unwrap();
    let database = state_dir.path().join(FILE_NAME);
    rusqlite::Connection::open(&database).unwrap().execute_batch(include_str!("fixtures/kynes-schema-3.sql")).unwrap();
    let harness = Harness::open(state_dir);
    let bob = harness.operator_with_keypair("bob").await;
    let pickup = |state: &str| Pickup { secret: format!("the pickup secret of the {state} request") };
    let status = async |state: &str| harness.collect(&pickup(state), 0).await.body["status"].clone();
    assert_eq!([status("pending").await, status("approved").await, status("denied").await], ["pending", "approved", "denied"]);
    let requested = harness.get("/api/requests", Some(&bob)).await.body["requests"][0]["requested"].clone();
    assert_eq!((&requested["expires-at"], &requested["lifetime-seconds"]), (&json!("2036-01-01T08:00:00Z"), &Value::Null));
    let approved = harness.approve(&pickup("pending"), &bob, &requested).await;
    assert_eq!((approved.status, &approved.body["token"]["expires-at"]), (StatusCode::CREATED, &json!("2036-01-01T08:00:00Z")));

    let id = harness.created(&bob, "team", "release", &release()).await;
    let harness = Harness::open(harness.stop());
    let bob = harness.sign_in("bob").await;
    assert_eq!(harness.template(&bob, &id).await.body["revision"], 1, "the upgrade happens once and what is stored stays");
}

#[tokio::test]
async fn agents_list_only_current_team_terms_and_a_request_keeps_the_revision_as_submitted() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let id = harness.created(&alice, "team", "release", &release()).await;
    harness.created(&alice, "personal", "release", &labelled("Private")).await;
    harness.created(&bob, "personal", "secret", &labelled("Bob's private label")).await;

    // The listing has no owner, author, timestamp or history, even when a personal template has the same name.
    let credentials = basic(WORKSPACE);
    let list = || harness.agent_call(Method::GET, "/api/agent/templates", Some(&credentials), None);
    let mut first = release();
    first["id"] = json!(id);
    first["name"] = json!("release");
    first["revision"] = json!(1);
    assert_eq!(list().await.body, json!([first]));
    assert_eq!(harness.revise(&alice, &id, 1, &labelled("Current when submitted")).await.status, StatusCode::CREATED);
    assert_eq!(list().await.body[0]["revision"], 2);

    let proposed = json!({ "template": "release", "subject": { "kind": "t3-thread", "id": "lead" } });
    let pickup = harness.submit_to_collect(&proposed).await;
    assert_eq!(harness.revise(&alice, &id, 2, &labelled("Too late")).await.status, StatusCode::CREATED);
    assert_eq!(harness.delete(&alice, &id).await.status, StatusCode::NO_CONTENT);
    let missing = harness.submit(&proposed).await;
    assert_refused(&missing, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
    assert_eq!(missing.body["field"], "template");
    let again = harness.submit_body(&pickup.submission(&proposed)).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.body["id"], pickup.id());
    let different = harness.submit_body(&pickup.submission(&with(&proposed, "label", json!("changed body")))).await;
    assert_refused(&different, CONFLICT, "pickup-hash-in-use");

    let replacement = harness.created(&bob, "team", "release", &labelled("A new template")).await;
    assert_ne!(replacement, id);
    let next = harness.submit_to_collect(&proposed).await;
    let uri = |pickup: &Pickup| format!("/api/requests/{}", pickup.id());
    assert_eq!(harness.get(&uri(&next), Some(&bob)).await.body["requested"]["label"], "A new template");
    let request = harness.get(&uri(&pickup), Some(&bob)).await;
    assert_eq!(
        request.body["requested"]["template"],
        json!({
            "name": "release", "owner": null, "revision": 2, "supplied": ["subject"]
        })
    );
    assert_eq!(request.body["requested"]["label"], "Current when submitted");
    let mut approval = request.body["requested"].clone();
    approval.as_object_mut().unwrap().remove("template");
    let blank = harness.approve(&pickup, &bob, &approval).await;
    assert_refused(&blank, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
    assert_eq!(blank.body["field"], "grants[1].value");
    approval["grants"][1]["value"] = json!("wyrd-company/kynes");
    harness.advance(time::Duration::hours(2));
    let approved = harness.approve(&pickup, &bob, &approval).await;
    assert_eq!(approved.status, StatusCode::CREATED, "{}", approved.text);
    assert_eq!(approved.body["token"]["label"], "Current when submitted");
    assert_eq!(approved.body["token"]["lifetime-seconds"], 28_800);
    assert_eq!(approved.body["token"]["issued-at"], "2026-12-16T10:00:00Z");
    assert_eq!(approved.body["token"]["expires-at"], "2026-12-16T18:00:00Z");
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "approved", "token": approved.body["token"]["token"] }));
}

#[tokio::test]
async fn a_personal_template_confirms_existence_only_and_only_its_owner_can_see_or_decide_the_request() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let bob = harness.operator_with_keypair("bob").await;
    let id = harness.created(&alice, "personal", "release", &release()).await;
    let proposed = json!({ "template": "alice/release", "subject": { "kind": "t3-thread", "id": "lead" } });
    let pickup = Pickup::new();
    let submit = pickup.submission(&with(
        &proposed,
        "grants",
        json!([
            { "name": "release", "value": "wyrd-company/kynes", "delegable": true }
        ]),
    ));
    for reference in ["alice/release", "alice/missing"] {
        let answer = harness.submit(&with(&with(&proposed, "template", json!(reference)), "label", json!(""))).await;
        assert_eq!(answer.body["field"], "label");
    }
    let missing = harness.submit(&with(&proposed, "template", json!("alice/missing"))).await;
    assert_eq!((missing.status, &missing.body["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("template")));
    let receipt = harness.submit_body(&submit).await;
    assert_eq!(receipt.status, StatusCode::CREATED);
    assert_eq!(
        receipt.body,
        json!({
            "id": pickup.id(), "status": "pending", "created-at": "2026-12-16T08:00:00Z",
            "review-url": format!("{PUBLIC_URL}/requests/{}", pickup.id())
        })
    );
    let own = harness.get("/api/requests", Some(&alice)).await;
    assert_eq!(own.body["requests"][0]["requested"]["template"]["name"], "alice/release");
    let path = format!("/api/requests/{}", pickup.id());
    for list in ["/api/requests", "/api/requests?state=all"] {
        assert_eq!(harness.get(list, Some(&bob)).await.body, json!({ "requests": [] }));
    }
    assert_refused(&harness.get(&path, Some(&bob)).await, NOT_FOUND, "not-found");
    assert_refused(&harness.deny(&pickup, &bob).await, NOT_FOUND, "not-found");
    assert_refused(&harness.approve(&pickup, &bob, &json!({})).await, NOT_FOUND, "not-found");
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    let wrong = harness.agent_call(Method::POST, &pickup.uri(), Some(&basic(OTHER)), Some(json!({ "pickup-secret": "wrong" }))).await;
    assert_refused(&wrong, NOT_FOUND, "not-found");

    // Deleting a template grants no other operator access to one of its pending requests.
    assert_eq!(harness.delete(&alice, &id).await.status, StatusCode::NO_CONTENT);
    assert_refused(&harness.get(&path, Some(&bob)).await, NOT_FOUND, "not-found");
    assert_eq!(harness.deny(&pickup, &alice).await.status, StatusCode::OK);
    let replay = harness.submit_body(&submit).await;
    assert_eq!(replay.status, StatusCode::OK);
    assert_eq!(replay.body, with(&receipt.body, "status", json!("denied")));
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "denied" }));
    assert_refused(&harness.approve(&pickup, &bob, &json!({})).await, NOT_FOUND, "not-found");
    assert_refused(&harness.deny(&pickup, &bob).await, NOT_FOUND, "not-found");
}

#[tokio::test]
async fn inherited_lifetimes_are_checked_at_review_and_do_not_change_the_submission_answer() {
    let harness = Harness::new();
    let alice = harness.operator_with_keypair("alice").await;
    let life = (time::macros::datetime!(9999-12-31 23:59:59 UTC) - harness.now()).whole_seconds();
    harness.created(&alice, "personal", "short", &with(&release(), "lifetime-seconds", json!(3600))).await;
    harness.created(&alice, "personal", "long", &with(&release(), "lifetime-seconds", json!(life))).await;
    harness.advance(time::Duration::seconds(1));
    let proposed = json!({
        "subject": { "kind": "t3-thread", "id": "lead" },
        "grants": [{ "name": "release", "value": "project", "delegable": false }]
    });
    for (name, expected) in [("alice/short", StatusCode::CREATED), ("alice/long", StatusCode::UNPROCESSABLE_ENTITY)] {
        let pickup = harness.submit_to_collect(&with(&proposed, "template", json!(name))).await;
        let answer = harness.get(&format!("/api/requests/{}", pickup.id()), Some(&alice)).await;
        let mut approval = answer.body["requested"].clone();
        approval.as_object_mut().unwrap().remove("template");
        let result = harness.approve(&pickup, &alice, &approval).await;
        assert_eq!(result.status, expected, "{}", result.text);
        if expected == StatusCode::UNPROCESSABLE_ENTITY {
            assert_eq!(result.body["field"], "lifetime-seconds");
            assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
            approval["lifetime-seconds"] = json!(3600);
            assert_eq!(harness.approve(&pickup, &alice, &approval).await.status, StatusCode::CREATED);
        }
    }
}

fn proposal(terms: &Value) -> Value {
    with(&with(terms, "kind", json!("template")), "requested-by", json!({ "kind": "t3-thread", "id": "wrote-the-template" }))
}

fn revision_proposal(id: &str, number: i64, terms: &Value) -> Value {
    with(&with(&proposal(terms), "revises", json!(id)), "replaces", json!(number))
}

fn approve_new(scope: &str, name: &str, terms: &Value) -> Value {
    with(&with(terms, "scope", json!(scope)), "name", json!(name))
}

fn approve_revision(id: &str, replaces: i64, terms: &Value) -> Value {
    with(&with(terms, "id", json!(id)), "replaces", json!(replaces))
}

#[tokio::test]
async fn a_revision_proposal_keeps_its_identity_across_changes_and_deletion() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let bob = harness.sign_in("bob").await;
    let id = harness.created(&alice, "team", "release", &release()).await;
    let proposed = revision_proposal(&id, 1, &labelled("Agent revision"));
    let pickup = harness.submit_to_collect(&proposed).await;

    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    assert_eq!(harness.template(&bob, &id).await.body["revision"], 1);
    assert_eq!(harness.revise(&bob, &id, 1, &labelled("Operator revision")).await.status, StatusCode::CREATED);
    assert_refused(&harness.submit(&proposed).await, CONFLICT, "template-changed");
    assert_eq!(harness.submit_body(&pickup.submission(&proposed)).await.status, StatusCode::OK);
    let different = pickup.submission(&with(&proposed, "label", json!("Changed retry")));
    assert_refused(&harness.submit_body(&different).await, CONFLICT, "pickup-hash-in-use");

    let before = approve_revision(&id, 1, &labelled("My edited revision"));
    assert_refused(&harness.approve(&pickup, &alice, &before).await, CONFLICT, "template-changed");
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));

    assert_eq!(harness.delete(&alice, &id).await.status, StatusCode::NO_CONTENT);
    let fresh = harness.created(&bob, "team", "release", &labelled("A different template")).await;
    assert_ne!(fresh, id);
    let current = approve_revision(&id, 2, &labelled("My edited revision"));
    assert_refused(&harness.approve(&pickup, &alice, &current).await, NOT_FOUND, "not-found");
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    assert_eq!(harness.template(&alice, &fresh).await.body["label"], "A different template");

    let missing = harness.submit(&proposed).await;
    assert_refused(&missing, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
    assert_eq!(missing.body["field"], "revises");
    let private = harness.created(&alice, "personal", "release", &labelled("Private terms")).await;
    let private = harness.submit(&revision_proposal(&private, 1, &labelled("Guess"))).await;
    assert_eq!(private.body, missing.body);
    assert_eq!(harness.submit_body(&pickup.submission(&proposed)).await.status, StatusCode::OK);
    let pending = harness.get(&format!("/api/requests/{}", pickup.id()), Some(&bob)).await;
    assert_eq!(pending.body["requested"]["revises"], id);
    assert_eq!(pending.body["requested"]["source-name"], "release");
    assert_eq!(pending.body["requested"]["replaces"], 1);
    assert_eq!(harness.deny(&pickup, &bob).await.status, StatusCode::OK);
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "denied" }));
}

#[tokio::test]
async fn proposal_approval_and_revision_are_atomic_and_pickup_keeps_the_approved_snapshot() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let bob = harness.sign_in("bob").await;
    let id = harness.created(&alice, "team", "release", &release()).await;
    let first = harness.submit_to_collect(&revision_proposal(&id, 1, &labelled("First proposal"))).await;
    let second = harness.submit_to_collect(&revision_proposal(&id, 1, &labelled("Second proposal"))).await;
    let source_request = harness
        .submit_to_collect(&json!({
            "kind": "token", "template": "release", "subject": { "kind": "t3-thread", "id": "uses-first-revision" },
        }))
        .await;
    let source_uri = format!("/api/requests/{}", source_request.id());
    let before = harness.get(&source_uri, Some(&alice)).await.body;
    let edit = approve_revision(&id, 1, &labelled("Edited and approved"));
    let (one, two) = tokio::join!(harness.approve(&first, &alice, &edit), harness.approve(&second, &bob, &edit));
    let (approved, refused, winner, loser, operator) =
        if one.status == StatusCode::CREATED { (one, two, first, second, &alice) } else { (two, one, second, first, &bob) };
    assert_eq!(approved.status, StatusCode::CREATED);
    assert_refused(&refused, CONFLICT, "template-changed");
    assert_eq!(harness.collect(&loser, 0).await.body, json!({ "status": "pending" }));
    assert_refused(&harness.approve(&winner, operator, &edit).await, CONFLICT, "request-already-decided");
    assert_eq!(harness.revisions(&alice, &id).await.len(), 2);
    assert_eq!(harness.get(&source_uri, Some(&alice)).await.body, before);
    assert_eq!(approved.body["template"]["request-id"], winner.id());
    assert_eq!(approved.body["request"]["approved"], approved.body["template"]);
    let collected = harness.collect(&winner, 0).await;
    assert_eq!(collected.body["template"]["revision"], 2);
    assert_eq!(collected.body["template"]["label"], "Edited and approved");
    assert_eq!(collected.body["template"]["id"], id);
    assert_eq!(content(&collected.body["template"]), labelled("Edited and approved"));
    assert_eq!(collected.body["template"].as_object().unwrap().len(), 9);

    assert_eq!(harness.revise(&bob, &id, 2, &labelled("Next")).await.status, StatusCode::CREATED);
    assert_eq!(harness.delete(&alice, &id).await.status, StatusCode::NO_CONTENT);
    let harness = Harness::open(harness.stop());
    assert_eq!(harness.collect(&winner, 0).await.body, collected.body);
    assert_eq!(harness.collect(&loser, 0).await.body, json!({ "status": "pending" }));
}

#[tokio::test]
async fn a_proposal_can_be_saved_to_either_scope_without_disclosing_a_personal_template() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let bob = harness.sign_in("bob").await;
    let alice_personal = harness.created(&alice, "personal", "release", &labelled("Alice's private terms")).await;
    let bob_personal = harness.created(&bob, "personal", "release", &labelled("Bob's private terms")).await;
    let new = |scope: Option<&str>| {
        let mut proposed = with(&proposal(&release()), "name", json!("release"));
        if let Some(scope) = scope {
            proposed["scope"] = json!(scope);
        }
        proposed
    };

    // Personal templates cause no team collision and a proposal in personal scope names no operator or private id.
    let team = harness.submit_to_collect(&new(None)).await;
    let personal = harness.submit_to_collect(&new(Some("personal"))).await;
    let saved = harness.approve(&team, &alice, &approve_new("team", "release", &release())).await;
    assert_eq!(saved.status, StatusCode::CREATED);
    let team_id = saved.body["template"]["id"].as_str().unwrap();
    assert_eq!(harness.collect(&team, 0).await.body["template"]["id"], team_id);
    assert_refused(&harness.submit(&new(None)).await, CONFLICT, "template-name-in-use");
    assert_refused(
        &harness.approve(&personal, &alice, &approve_new("team", "release", &release())).await,
        CONFLICT,
        "template-name-in-use",
    );
    assert_refused(
        &harness.approve(&personal, &alice, &approve_new("personal", "release", &release())).await,
        CONFLICT,
        "template-name-in-use",
    );
    assert_eq!(harness.collect(&personal, 0).await.body, json!({ "status": "pending" }));
    let saved = harness.approve(&personal, &alice, &approve_new("personal", "private", &labelled("Different secret terms"))).await;
    assert_eq!(saved.status, StatusCode::CREATED);
    assert_eq!(harness.collect(&personal, 0).await.body, json!({ "status": "approved" }));
    let stored = harness.get(&format!("/api/requests/{}", personal.id()), Some(&bob)).await;
    assert_refused(&stored, NOT_FOUND, "not-found");

    let revision = harness.submit_to_collect(&new(Some("personal"))).await;
    let wrong = harness.approve(&revision, &alice, &approve_revision(&bob_personal, 1, &labelled("Wrong"))).await;
    let missing = harness.approve(&revision, &alice, &approve_revision("00000000000000000000000000000000", 1, &labelled("Wrong"))).await;
    assert_refused(&wrong, NOT_FOUND, "not-found");
    assert_eq!(wrong.body, missing.body);
    assert_eq!(harness.collect(&revision, 0).await.body, json!({ "status": "pending" }));
    let save = approve_revision(&alice_personal, 1, &labelled("Approved personal terms"));
    assert_eq!(harness.approve(&revision, &alice, &save).await.status, StatusCode::CREATED);
    assert_eq!(harness.collect(&revision, 0).await.body, json!({ "status": "approved" }));
    assert_eq!(harness.template(&alice, &alice_personal).await.body["label"], "Approved personal terms");
    assert_eq!(harness.template(&bob, &bob_personal).await.body["label"], "Bob's private terms");
    let listed = harness.agent_call(Method::GET, "/api/agent/templates", Some(&basic(WORKSPACE)), None).await;
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    assert_eq!(listed.body[0]["id"], team_id);
}

#[tokio::test]
async fn a_template_proposal_cannot_present_a_voucher_or_leave_half_an_approval() {
    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let proposed = with(&proposal(&release()), "name", json!("release"));
    for invalid in [
        with(&proposed, "voucher", json!("not-a-voucher")),
        with(&proposed, "subject", json!({ "kind": "other", "id": "token-subject" })),
        with(&proposed, "requested-by", json!({ "kind": "other", "id": "" })),
        with(&proposed, "limits", json!({ "expires-at": "2030-01-01T00:00:00Z" })),
        with(&proposed, "directives", json!(vec!["Wait for CI"; 101])),
    ] {
        assert_refused(&harness.submit(&invalid).await, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
    }
    assert_eq!(harness.get("/api/requests", Some(&alice)).await.body, json!({ "requests": [] }));
    let pickup = harness.submit_to_collect(&proposed).await;
    let token = release_night("2030-01-01T00:00:00Z");
    assert_refused(&harness.approve(&pickup, &alice, &token).await, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
    let existing = harness.created(&alice, "team", "existing", &release()).await;
    let invalid_terms = with(&release(), "limits", json!({ "expires-at": "2030-01-01T00:00:00Z" }));
    for invalid in [approve_new("team", "release", &invalid_terms), approve_revision(&existing, 1, &invalid_terms)] {
        let refused = harness.approve(&pickup, &alice, &invalid).await;
        assert_refused(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid-request");
        assert_eq!(refused.body["field"], "limits.expires-at");
        assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
        assert_eq!(harness.listed(&alice).await, ["existing"]);
        assert_eq!(harness.template(&alice, &existing).await.body["revision"], 1);
    }
    let connection = rusqlite::Connection::open(harness.state_dir.path().join(FILE_NAME)).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_template_decision BEFORE UPDATE ON requests
         WHEN NEW.kind = 'template' AND NEW.status = 'approved' BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
        )
        .unwrap();
    let save = approve_new("team", "release", &release());
    assert_refused(&harness.approve(&pickup, &alice, &save).await, StatusCode::SERVICE_UNAVAILABLE, "storage-unavailable");
    assert_eq!(harness.listed(&alice).await, ["existing"]);
    assert_eq!(harness.collect(&pickup, 0).await.body, json!({ "status": "pending" }));
    connection.execute_batch("DROP TRIGGER fail_template_decision").unwrap();
    assert_eq!(harness.approve(&pickup, &alice, &save).await.status, StatusCode::CREATED);
    assert_eq!(harness.listed(&alice).await, ["existing", "release"]);
    let without_pickup =
        harness.agent_call(Method::POST, &pickup.uri(), Some(&basic(WORKSPACE)), Some(json!({ "pickup-secret": "wrong" }))).await;
    assert_refused(&without_pickup, NOT_FOUND, "not-found");
    assert!(!harness.database_text().contains(&pickup.secret));
}

#[tokio::test]
async fn concurrent_decisions_check_pending_inside_the_template_approval_transaction() {
    use kynes::server::store::DenyOutcome;
    use kynes::server::store::templates::{RevisionRecord, TemplateApproval, TemplateDestination, TemplateRecord};

    let harness = Harness::new();
    let alice = harness.sign_in("alice").await;
    let bob = harness.sign_in("bob").await;
    let store = harness.service.store();
    let at = harness.now().unix_timestamp();

    // Both HTTP handlers can have read the same pending request before either calls
    // the store. Exercise that boundary using disjoint names, so neither a revision
    // conflict nor a unique name can mask a second successful decision.
    let pickup = harness.submit_to_collect(&with(&proposal(&release()), "name", json!("racing"))).await;
    let id = pickup.id();
    let destination = |id_byte: &str, name: &str, author: &str, request_id: &str| {
        TemplateDestination::New(TemplateRecord {
            id: id_byte.repeat(32),
            owner: None,
            name: name.to_owned(),
            current: RevisionRecord {
                number: 1,
                content: release().to_string(),
                author: author.to_owned(),
                created: at,
                request_id: Some(request_id.to_owned()),
            },
        })
    };
    let (first, second) = tokio::join!(
        store.approve_template(&id, "alice", at, destination("a", "first", "alice", &id)),
        store.approve_template(&id, "bob", at, destination("b", "second", "bob", &id)),
    );
    let (winner, loser) = match (first.unwrap(), second.unwrap()) {
        (TemplateApproval::Approved { template, .. }, TemplateApproval::AlreadyDecided { .. }) => (template.name, "second"),
        (TemplateApproval::AlreadyDecided { .. }, TemplateApproval::Approved { template, .. }) => (template.name, "first"),
        _ => panic!("exactly one concurrent approval must create a template"),
    };
    assert_eq!(harness.listed(&alice).await, [winner.as_str()]);
    assert_ne!(winner, loser);
    assert_eq!(harness.collect(&pickup, 0).await.body["template"]["name"], winner);

    let pickup = harness.submit_to_collect(&with(&proposal(&release()), "name", json!("approve-or-deny"))).await;
    let id = pickup.id();
    let (denial, approval) =
        tokio::join!(store.deny_request(&id, "alice", at), store.approve_template(&id, "bob", at, destination("c", "third", "bob", &id)),);
    let collected = harness.collect(&pickup, 0).await.body;
    match (denial.unwrap(), approval.unwrap()) {
        (DenyOutcome::Denied(_), TemplateApproval::AlreadyDecided { .. }) => {
            assert_eq!(collected, json!({ "status": "denied" }));
            assert!(!harness.listed(&bob).await.contains(&"third".to_owned()));
        }
        (DenyOutcome::AlreadyDecided { .. }, TemplateApproval::Approved { .. }) => {
            assert_eq!(collected["template"]["name"], "third");
        }
        _ => panic!("exactly one of approval and denial must decide the request"),
    }
}
