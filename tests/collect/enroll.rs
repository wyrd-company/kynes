//! `kynes enroll` against the real service, and what it makes of an answer that the service does not give.

use super::*;

/// A machine whose key nobody knows yet, and that key.
fn stranger(world: &World) -> (Agent, Identity) {
    let (agent, key) = (world.agent(), Identity::plain(50));
    std::fs::write(agent.home.path().join("key"), key.file()).unwrap();
    (agent, key)
}

impl World {
    /// The id, status and label of the key of `identity`, as the operators see it.
    fn enrolled(&self, identity: &Identity) -> Option<(String, String, Value)> {
        let (status, body) = self.operate(Method::GET, "/api/client-keys", None);
        assert_eq!(status, 200, "{body}");
        let keys = body["client-keys"].as_array().unwrap();
        let key = keys.iter().find(|key| key["fingerprint"] == identity.fingerprint())?;
        Some((key["id"].as_str().unwrap().to_owned(), key["status"].as_str().unwrap().to_owned(), key["label"].clone()))
    }

    fn decide(&self, identity: &Identity, decision: &str, body: Value) -> u16 {
        let (id, ..) = self.enrolled(identity).unwrap();
        self.operate(Method::POST, &format!("/api/client-keys/{id}/{decision}"), Some(&body)).0
    }

    /// Starts `kynes enroll --wait`, and returns once it has submitted the key and looked at whether it is approved.
    fn enrolling(&self, agent: &Agent, args: &[&str]) -> Child {
        self.gate.then([]);
        let started = agent.command(&with(&["enroll", "--wait"], args)).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        self.gate.await_arrival("/enroll");
        self.gate.await_arrival("/enroll");
        started
    }
}

fn ended(child: Child) -> Ended {
    child.wait_with_output().unwrap().into()
}

#[test]
fn a_waiting_enrollment_ends_when_an_operator_approves_the_key_which_then_submits_under_its_name() {
    let world = World::new();
    let (agent, key) = stranger(&world);
    assert_eq!(agent.run(REQUEST, 2).stdout, "", "nobody trusts the key yet");
    let waiting = world.enrolling(&agent, &["--label", "proposed"]);
    let (_, status, label) = world.enrolled(&key).unwrap();
    assert_eq!((status.as_str(), label), ("pending", json!("proposed")));
    assert_eq!(world.decide(&key, "approve", json!({ "label": "build-box" })), 200);
    let ended = agent.check(ended(waiting), 0);
    let fingerprint = key.fingerprint();
    assert_eq!(ended.stdout, format!("Fingerprint: {fingerprint}\nStatus:      approved\nLabel:       build-box\n"));
    assert!(ended.stderr.contains(&fingerprint), "the operator compares it while the command waits: {}", ended.stderr);
    let submissions =
        world.gate.arrived.lock().unwrap().iter().filter(|(path, body)| path == "/api/agent/enroll" && !body.is_empty()).count();
    assert_eq!(submissions, 1, "it is submitted once and then looked at");

    let id = submit(&agent);
    assert_eq!(world.operate(Method::GET, &format!("/api/requests/{id}"), None).1["client"], "build-box");
    // Run again it says so at once, waiting or not, whatever is proposed.
    for args in [&["--json"][..], &["--json", "--wait", "--label", "other"]] {
        let again = agent.run(&with(&["enroll"], args), 0).json();
        assert_eq!(
            (&again["status"], &again["label"], &again["fingerprint"]),
            (&json!("approved"), &json!("build-box"), &json!(fingerprint))
        );
    }

    // Revoked, it neither enrolls nor submits nor collects again.
    assert_eq!(world.decide(&key, "revoke", json!({})), 200);
    assert!(agent.run(&["enroll", "--wait"], 1).stderr.contains("client-revoked"));
    agent.run(REQUEST, 2);
    agent.run(&["collect", &id], 2);
    assert_eq!(agent.files(&id), SENT, "its directory stays");
}

#[test]
fn an_enrollment_that_does_not_wait_ends_pending_and_one_that_is_rejected_fails() {
    let world = World::new();
    let (agent, key) = stranger(&world);
    let fingerprint = key.fingerprint();
    let ended_at_once = agent.run(&["enroll"], 0);
    assert_eq!(ended_at_once.stdout, format!("Fingerprint: {fingerprint}\nStatus:      pending\n"));
    let (id, ..) = world.enrolled(&key).unwrap();
    let json_form = agent.run(&["enroll", "--json"], 0);
    assert_eq!(json_form.json(), json!({ "id": id, "fingerprint": fingerprint, "status": "pending", "label": null }));
    assert!(agent.kept().is_empty(), "there is no request to keep");

    let waiting = world.enrolling(&agent, &["--json"]);
    assert_eq!(world.decide(&key, "reject", json!({})), 204);
    let rejected = agent.check(ended(waiting), 1);
    assert!(rejected.stderr.contains("an operator rejected the key") && rejected.stdout.is_empty(), "{rejected:?}");

    // Enrolled again meanwhile by another command, it is another enrollment.
    let waiting = world.enrolling(&agent, &[]);
    assert_eq!(world.decide(&key, "reject", json!({})), 204);
    agent.run(&["enroll"], 0);
    assert!(agent.check(ended(waiting), 1).stderr.contains("rejected"));
}

#[test]
fn a_timeout_ends_an_enrollment_by_what_the_service_last_said() {
    let world = World::new();
    let (agent, key) = stranger(&world);
    world.gate.then([At::HoldRequest]);
    let unanswered = agent.run(&["enroll", "--wait", "--timeout", "1s", "--json"], 3);
    assert_eq!(unanswered.stdout, "");
    let pending = agent.run(&["enroll", "--wait", "--timeout", "3s", "--json"], 5);
    assert_eq!((&pending.json()["status"], &pending.json()["fingerprint"]), (&json!("pending"), &json!(key.fingerprint())));
    // Also while a look is held.
    world.gate.then([At::Pass, At::HoldRequest]);
    let started = Instant::now();
    agent.run(&["enroll", "--wait", "--timeout", "4s"], 5);
    assert!(started.elapsed() < Duration::from_secs(7), "{:?}", started.elapsed());
    for args in [&["--timeout", "1s"][..], &["--wait", "--timeout", "0s"], &["--wait", "--timeout", "999999999999999d"]] {
        agent.run(&with(&["enroll"], args), 2);
    }
}

#[test]
fn what_cannot_be_enrolled_is_refused_before_anything_is_sent() {
    let world = World::new();
    let (agent, _) = stranger(&world);
    std::fs::copy(support::ssh::fixture("ed25519"), agent.home.path().join("certified")).unwrap();
    std::fs::copy(support::ssh::fixture("ed25519-cert.pub"), agent.home.path().join("certified-cert.pub")).unwrap();
    let certificate = agent.run(&["enroll", "--ssh-identity", "cert-file:~/certified"], 2);
    assert!(certificate.stderr.contains("selects a certificate, which is not enrolled"), "{}", certificate.stderr);
    for label in ["Build Box", "", "-x", &"a".repeat(64)] {
        let refused = agent.run(&["enroll", &format!("--label={label}")], 2);
        assert!(refused.stderr.contains("lower-case letters"), "{label}: {}", refused.stderr);
    }
    let offline = agent.run(&["enroll", "--offline"], 2);
    assert!(offline.stderr.contains("offline"), "{}", offline.stderr);
    assert!(world.gate.arrived.lock().unwrap().is_empty());
    // One that the service refuses for want of room.
    world.gate.then([At::Answer(429, r#"{"code":"enrollment-full","message":"Too many keys."}"#.to_owned())]);
    assert!(agent.run(&["enroll", "--wait"], 1).stderr.contains("enrollment-full"));
    world.gate.then([At::Answer(503, r#"{"code":"replay-cache-full","message":"Try again."}"#.to_owned())]);
    agent.run(&["enroll", "--wait"], 3);
    world.gate.then([At::Answer(401, r#"{"code":"client-unauthorized","message":"No."}"#.to_owned())]);
    agent.run(&["enroll", "--wait"], 2);
}

/// Every answer to an enrollment, spoiled in every way: what the definition does not allow is no answer. A look comes two seconds after the submission, so for those there are only the answers that tell a look from a submission, and one of each fault.
pub fn check_answers(openapi: &OpenApi, endpoint: &str) {
    const AT_ONCE: usize = 2;
    let world = World::new();
    let (agent, key) = stranger(&world);
    let looks = endpoint.starts_with("GET");
    let id = "0123456789abcdef0123456789abcdef";
    let entry = |status: &str| json!({ "id": id, "fingerprint": key.fingerprint(), "status": status, "label": "build-box" });
    let with = |field: &str, value: Value| {
        let mut answer = entry("approved");
        answer[field] = value;
        answer
    };
    let another_key = with("fingerprint", json!(Identity::plain(51).fingerprint()));
    let another_id = with("id", json!("fedcba9876543210fedcba9876543210"));
    let error = |code: &str| json!({ "code": code, "message": "No." });
    let mut answers = vec![(200, entry("approved")), (201, entry("approved")), (200, another_key), (200, another_id)];
    if looks {
        answers.extend([(404, error("not-found")), (404, error("x")), (403, error("client-revoked")), (200, json!({}))]);
    } else {
        answers.extend([202, 204].map(|status| (status, entry("approved"))));
        answers.extend(extended(&entry("approved")).map(|answer| (200, answer)));
        answers.extend(spoiled(&entry("approved")).into_iter().map(|answer| (200, answer)));
        for status in [400, 403, 404, 422, 429] {
            answers.extend(["bad-request", "client-revoked", "invalid-request", "enrollment-full", "x"].map(|code| (status, error(code))));
        }
    }
    let check = |status: u16, answer: &Value| {
        // Each has a gate of its own, since several run at once.
        let gate = Gate::start();
        let first = looks.then(|| At::Answer(201, entry("pending").to_string()));
        gate.then(first.into_iter().chain([At::Answer(status, answer.to_string())]));
        let wait: &[&str] = if looks { &["--wait"] } else { &[] };
        let args = [&["enroll", "--json", "--service-url", &gate.url][..], wait].concat();
        let ended = Ended::from(agent.command(&args).output().unwrap());
        let mut known = answer.clone();
        if let Value::Object(object) = &mut known {
            let fields: &[&str] = if status >= 400 { &["code", "message", "field"] } else { &["id", "fingerprint", "status", "label"] };
            object.retain(|name, _| fields.contains(&name.as_str()));
        }
        let (method, uri) = endpoint.split_once(' ').unwrap();
        let defined = openapi.check(method, uri, None, status, Some("application/json"), known.to_string().as_bytes()).is_ok()
            && known.get("fingerprint").is_none_or(|answered| *answered == key.fingerprint());
        // Another id than the one submitted is another enrollment.
        let refused = status >= 400 || (looks && known["id"] != id);
        let expected = if !defined { 3 } else { i32::from(refused) };
        let what = format!("{endpoint} answered {status} {answer}: {ended:?}");
        assert_eq!(ended.code, Some(expected), "{what}");
        if expected == 0 {
            assert_eq!(ended.json(), known, "{what}");
        } else {
            assert_eq!(ended.stdout, "", "{what}");
        }
        defined
    };
    let seen: Vec<bool> = std::thread::scope(|scope| {
        let (check, answers) = (&check, &answers);
        let parts = (0..AT_ONCE).map(|part| {
            scope.spawn(move || {
                let mine = answers.iter().skip(part).step_by(AT_ONCE);
                mine.map(|(status, answer)| check(*status, answer)).collect::<Vec<_>>()
            })
        });
        let parts: Vec<_> = parts.collect();
        parts.into_iter().flat_map(|part| part.join().unwrap()).collect()
    });
    assert!(seen.contains(&true) && seen.contains(&false), "{endpoint}");
}
