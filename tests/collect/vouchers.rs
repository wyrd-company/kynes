//! `kynes request` with a voucher: it ends with a token without an operator, at whatever point the command, the service or what is between them stops. Each test counts the tokens there are and how much of the voucher is used.

use super::*;

/// The terms of the acceptance scenario, for `max_tokens` tokens within an hour.
fn release(max_tokens: i64) -> Value {
    json!({
        "label": "Kynes release night",
        "operator-choice": { "delegable": true },
        "grants": [{ "name": "merge", "value": "wyrd-company/kynes", "delegable": true }],
        "directives": ["Do not merge until CI is green"],
        "lifetime-seconds": 28_800,
        "limits": { "valid-for-seconds": 3600, "max-tokens": max_tokens },
    })
}

impl World {
    /// Creates a voucher, and returns its id and its text.
    fn voucher(&self, max_tokens: i64) -> (String, String) {
        let (status, created) = self.operate(Method::POST, "/api/vouchers", Some(&release(max_tokens)));
        assert_eq!(status, 201, "{created}");
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        (text(&created["voucher"]["id"]), text(&created["text"]))
    }

    /// How much of the voucher is used, and the state of each token it produced.
    fn standing(&self, id: &str) -> (i64, Vec<String>) {
        let (status, entry) = self.operate(Method::GET, &format!("/api/vouchers/{id}"), None);
        assert_eq!(status, 200, "{entry}");
        let states = entry["tokens"].as_array().unwrap().iter().map(|token| token["state"].as_str().unwrap().to_owned());
        (entry["tokens-used"].as_i64().unwrap(), states.collect())
    }

    fn cancel(&self, id: &str) {
        let (status, body) = self.operate(Method::POST, &format!("/api/vouchers/{id}/cancel"), Some(&json!({ "revoke-tokens": true })));
        assert_eq!(status, 200, "{body}");
    }

    /// Waits until a request with one of `statuses` is stored.
    fn await_status(&self, statuses: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.requests().values().any(|status| statuses.contains(&status.as_str())) {
            assert!(Instant::now() < deadline, "{:?}", self.requests());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// An agent that was handed the voucher `text`, in a file outside the state directory.
    fn agent_with(&self, text: &str) -> Agent {
        let agent = self.agent();
        std::fs::write(agent.home.path().join("voucher.txt"), format!("{text}\n")).unwrap();
        agent.vouchers.lock().unwrap().insert(text.strip_prefix("kynes-voucher.").unwrap().to_owned());
        agent
    }

    /// Nothing in the service's state directory holds the voucher `text`.
    fn assert_kept_out(&self, text: &str) {
        assert!(!holds(self.state.path(), text), "the service stored it");
    }
}

/// Whether a file under `dir` holds the secret of the voucher `text`.
fn holds(dir: &Path, text: &str) -> bool {
    let secret = text.strip_prefix("kynes-voucher.").unwrap().as_bytes();
    std::fs::read_dir(dir).into_iter().flatten().map(|entry| entry.unwrap().path()).any(|path| {
        if path.is_dir() { holds(&path, text) } else { std::fs::read(&path).unwrap().windows(secret.len()).any(|part| part == secret) }
    })
}

const PRESENT: &[&str] = &["request", "--voucher-file", "voucher.txt"];

fn one(state: &str) -> (i64, Vec<String>) {
    (1, vec![state.to_owned()])
}

#[test]
fn a_voucher_gives_a_thread_a_token_for_itself_and_for_another_until_it_is_used_up() {
    let world = World::new();
    let (id, text) = world.voucher(3);
    let agent = world.agent_with(&text);
    let merge = "merge=wyrd-company/kynes";

    // For itself. It does not wait, and collects all the same.
    let ended = agent.run(PRESENT, 0);
    let request = agent.kept().pop().unwrap();
    let file = agent.dir(&request).join("token");
    let printed = format!(
        "Token collected.\nId:         {request}\nStatus:     approved\nReview URL: {}/requests/{request}\nToken file: {}\n",
        world.gate.url,
        file.display()
    );
    assert_eq!(ended.stdout, printed);
    assert_eq!(agent.files(&request), COLLECTED, "the submission, which holds the voucher, is gone");
    let verified = agent.run(&["verify", "--token-file", file.to_str().unwrap(), "--grant", merge], 0);
    assert!(verified.stdout.contains("operator=alice"), "{}", verified.stdout);

    // For a second thread, with less, from the variable and with --json.
    let mut presenting = agent.command(&["request", "--as", "t3-thread:helper", "--grant", merge, "--ttl", "2h", "--json"]);
    let ended = agent.check(presenting.env("KYNES_VOUCHER", &text).output().unwrap().into(), 0).json();
    let (_, entry) = world.operate(Method::GET, &format!("/api/requests/{}", ended["id"].as_str().unwrap()), None);
    let file = ended["token-file"].as_str().unwrap();
    let expected = json!({
        "id": ended["id"], "status": "approved", "created-at": entry["created-at"],
        "review-url": format!("{}/requests/{}", world.gate.url, ended["id"].as_str().unwrap()), "token-file": file,
    });
    assert_eq!(ended, expected);
    let mut helper = world.agent();
    helper.env.insert("T3CODE_THREAD_ID".to_owned(), "helper".to_owned());
    let token = helper.run(&["verify", "--token-file", file, "--json"], 0).json();
    assert_eq!(token["grants"], json!([{ "name": "merge", "value": "wyrd-company/kynes", "delegable": false }]));
    let time = |field: &str| OffsetDateTime::parse(token[field].as_str().unwrap(), &Rfc3339).unwrap();
    assert_eq!(time("expires") - time("issued"), time::Duration::hours(2));
    assert!(agent.run(&["verify", "--token-file", file], 1).stdout.contains("not-holder"));

    // More than it covers is refused, and nobody is asked for it. Then the third token, and no fourth.
    for (beyond, says) in [
        (&["--grant", "release=wyrd-company/kynes"], "(grants[0]): the voucher does not hold this grant"),
        (&["--ttl", "9h"], "the voucher's tokens last 28800 seconds at most"),
    ] {
        let ended = agent.run(&with(PRESENT, beyond), 1);
        assert!(ended.stderr.contains("token request rejected") && ended.stderr.contains(says), "{}", ended.stderr);
    }
    assert_eq!((agent.kept().len(), world.standing(&id).0), (2, 2), "a refused request leaves nothing and uses nothing");
    agent.run(&with(PRESENT, &["--no-grants", "--wait", "--timeout", "1m"]), 0);
    let ended = agent.run(&with(PRESENT, &["--wait"]), 1);
    assert!(ended.stderr.contains("rejected (voucher-used-up)"), "{}", ended.stderr);
    assert_eq!(world.standing(&id), (3, vec!["live".to_owned(); 3]));
    assert_eq!(world.operate(Method::GET, "/api/requests", None).1, json!({ "requests": [] }), "no operator had to decide anything");

    // Each is collected again while it is live, whatever became of the voucher, and none once the voucher's tokens are revoked.
    let again = agent.run(&["collect", &request, "--json"], 0).json();
    assert_eq!(again["token-file"], json!(agent.dir(&request).join("token")));
    world.cancel(&id);
    assert!(agent.run(&["collect", &request], 1).stderr.contains("the operator revoked the token"));
    assert!(agent.run(PRESENT, 1).stderr.contains("rejected (voucher-cancelled)"));
    world.assert_kept_out(&text);
    assert!(!holds(&agent.home.path().join(".local"), &text));
}

/// The service stops at a step of signing, while the command that presents the voucher waits for its answer. The command sends the same submission again, and ends as the request does.
#[test]
fn a_stop_of_the_service_at_each_step_yields_one_token_or_none_and_uses_the_voucher_once() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum StopAt {
        /// Before the submission arrives.
        Unsent,
        Step(Step),
        /// The token was signed and could not be stored.
        NotStored,
        /// The token is stored, and the answer has not arrived.
        Stored,
    }
    std::thread::scope(|scope| {
        for at in [StopAt::Unsent, StopAt::Step(Step::Signing), StopAt::Step(Step::Signed), StopAt::NotStored, StopAt::Stored] {
            scope.spawn(move || {
                let world = World::new();
                let (id, text) = world.voucher(1);
                let agent = world.agent_with(&text);
                let reached = match at {
                    StopAt::Step(step) => Some(world.keys.stop_at(step)),
                    _ => None,
                };
                match at {
                    StopAt::Unsent => world.stop(),
                    StopAt::NotStored => world.fail_storing(true),
                    StopAt::Stored => world.gate.then([At::LoseAnswer]),
                    StopAt::Step(_) => {}
                }
                let running = agent.start(&with(PRESENT, &["--json"]));
                let request = running.id.clone();
                world.gate.await_arrival("/requests");
                match at {
                    StopAt::Unsent => {}
                    StopAt::Step(_) => {
                        reached.unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                        assert_eq!(world.requests()[&request], "issuing", "{at:?}: the use is stored before the key is used");
                    }
                    // The retry proves the first answer reported the failed store.
                    StopAt::NotStored => {
                        world.gate.await_arrival("/requests");
                        assert_eq!(world.requests()[&request], "issuing", "{at:?}: the signed token was not stored");
                    }
                    StopAt::Stored => world.await_status(&["approved"]),
                }
                if at != StopAt::Unsent {
                    world.stop();
                }
                assert_eq!(agent.files(&request), UNSENT, "{at:?}: the submission is kept until it is answered");
                world.start();
                if at == StopAt::NotStored {
                    // A retry can already be storing the held token when shutdown starts.
                    // Leave the failure in place until the restart marks the claim interrupted.
                    world.fail_storing(false);
                }
                let signed = world.keys.signed.load(Ordering::SeqCst);
                let yields = matches!(at, StopAt::Unsent | StopAt::Stored);
                let ended = agent.check(running.wait(), if yields { 0 } else { 1 });
                let (status, tokens) = if yields { ("approved", 1) } else { ("interrupted", 0) };
                assert_eq!((&ended.json()["id"], &ended.json()["status"]), (&json!(request), &json!(status)), "{at:?}");
                assert_eq!(ended.stderr.contains("one use of the voucher is spent"), !yields, "{at:?}: {}", ended.stderr);
                assert_eq!(world.requests(), BTreeMap::from([(request.clone(), status.to_owned())]), "{at:?}");
                assert_eq!((world.tokens(), world.standing(&id).0), (tokens, 1), "{at:?}");
                assert_eq!(agent.kept().len(), tokens as usize, "{at:?}: the directory of a request without a token goes");
                // Sent again once more, it says the same and signs nothing.
                let (code, again) = world.submit_again();
                assert_eq!((code, &again["status"]), (200, &json!(status)), "{at:?}");
                let once = if at == StopAt::Unsent { 1 } else { signed };
                assert_eq!((world.tokens(), world.keys.signed.load(Ordering::SeqCst)), (tokens, once), "{at:?}");
                assert!(once <= 1, "{at:?}");
                // The interrupted use is spent.
                assert!(agent.run(PRESENT, 1).stderr.contains("voucher-used-up"), "{at:?}");
                world.assert_kept_out(&text);
            });
        }
    });
}

/// The command is stopped at each point, and `kynes collect` goes on with the id that it had printed.
#[test]
fn a_command_stopped_at_each_point_is_resumed_to_one_token_with_one_use() {
    std::thread::scope(|scope| {
        // Before its submission arrives; while the token is signed; once the request is stored and before the answer arrives; and before it collects.
        for (at, statuses) in [
            (vec![At::HoldRequest], &[][..]),
            (vec![At::Pass], &["issuing"]),
            (vec![At::HoldAnswer], &["approved"]),
            (vec![At::Pass, At::HoldRequest], &["approved"]),
            (vec![At::Pass, At::HoldAnswer], &["approved"]),
        ] {
            scope.spawn(move || {
                let world = World::new();
                let (id, text) = world.voucher(1);
                let agent = world.agent_with(&text);
                let signing = (*statuses == ["issuing"]).then(|| world.keys.hold());
                world.gate.then(at.clone());
                let running = agent.start(PRESENT);
                for (index, _) in at.iter().enumerate() {
                    world.gate.await_arrival(if index == 0 { "/requests" } else { "/pickup" });
                }
                if !statuses.is_empty() {
                    world.await_status(statuses);
                }
                let request = running.kill();
                let answered = at.len() == 2;
                assert_eq!(agent.files(&request), if answered { SENT } else { UNSENT }, "{at:?}");
                let holds_voucher = holds(&agent.dir(&request), &text);
                assert_eq!(holds_voucher, !answered, "{at:?}: it is kept for as long as it may have to be sent again");
                if let Some(signing) = signing {
                    signing.send(()).unwrap();
                }
                // Without the voucher at hand, and without --wait.
                std::fs::remove_file(agent.home.path().join("voucher.txt")).unwrap();
                let collected = agent.run(&["collect", &request, "--json"], 0).json();
                assert_eq!(collected["token-file"], json!(agent.dir(&request).join("token")), "{at:?}");
                assert!(!holds(&agent.dir(&request), &text), "{at:?}");
                assert_eq!((world.standing(&id), world.tokens()), (one("live"), 1), "{at:?}");
                assert_eq!(world.keys.signed.load(Ordering::SeqCst), 1, "{at:?}");
                world.assert_kept_out(&text);
            });
        }
    });
}

#[test]
fn a_submission_that_is_lost_or_not_answered_is_sent_again_and_uses_the_voucher_once() {
    let unavailable = || At::Answer(503, r#"{"code":"custody-unavailable","message":"Not now."}"#.to_owned());
    std::thread::scope(|scope| {
        for losses in
            [vec![At::LoseRequest], vec![At::LoseAnswer], vec![unavailable(), At::LoseAnswer], vec![At::Answer(502, String::new())]]
        {
            scope.spawn(move || {
                let world = World::new();
                let (id, text) = world.voucher(2);
                let agent = world.agent_with(&text);
                world.gate.then(losses.clone());
                agent.run(PRESENT, 0);
                let submissions = world.gate.submissions();
                assert_eq!(submissions.len(), losses.len() + 1, "{losses:?}");
                assert!(submissions.iter().all(|body| *body == submissions[0]), "{losses:?}: the same body, byte for byte");
                assert_eq!((world.standing(&id), agent.kept().len()), (one("live"), 1), "{losses:?}");
            });
        }
        // The pickup is tried again too, also when the command was not told to wait.
        scope.spawn(move || {
            let world = World::new();
            let (id, text) = world.voucher(2);
            let agent = world.agent_with(&text);
            world.gate.then([At::Pass, At::LoseAnswer, unavailable()]);
            agent.run(PRESENT, 0);
            assert_eq!((world.standing(&id), world.gate.submissions().len()), (one("live"), 1));
        });
    });
}

#[test]
fn a_command_that_ends_without_the_answer_keeps_what_collect_needs() {
    let refused = || At::Answer(401, r#"{"code":"client-unauthorized","message":"No."}"#.to_owned());
    std::thread::scope(|scope| {
        for (attempts, more, code, files) in [
            (vec![refused()], &[][..], 2, UNSENT),
            (vec![At::LoseAnswer, refused()], &[], 2, UNSENT),
            (vec![At::Pass, refused()], &[], 2, SENT),
            (vec![At::HoldAnswer], &["--wait", "--timeout", "2s"], 3, UNSENT),
            (vec![At::Pass, At::HoldAnswer], &["--wait", "--timeout", "2s"], 5, SENT),
        ] {
            scope.spawn(move || {
                let world = World::new();
                let (id, text) = world.voucher(1);
                let agent = world.agent_with(&text);
                world.gate.then(attempts.clone());
                let ended = agent.run(&with(PRESENT, more), code);
                let request = agent.kept().pop().unwrap();
                assert!(ended.stderr.contains(&format!("`kynes collect {request} --wait` goes on from here.")), "{}", ended.stderr);
                assert_eq!(agent.files(&request), files, "{attempts:?}");
                agent.run(&["collect", &request], 0);
                assert_eq!((world.standing(&id), world.tokens()), (one("live"), 1), "{attempts:?}");
            });
        }
    });
}

#[test]
fn a_voucher_cancelled_while_the_token_is_signed_ends_the_command_and_the_one_that_resumes_it() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        /// The token is signed, and the command is still there.
        Signed,
        /// The command was killed before that, and `kynes collect` resumes.
        Resumed,
        /// The service stops before that, so that nothing is left to discard.
        Stopped,
    }
    std::thread::scope(|scope| {
        for then in [Then::Signed, Then::Resumed, Then::Stopped] {
            scope.spawn(move || {
                let world = World::new();
                let (id, text) = world.voucher(1);
                let agent = world.agent_with(&text);
                let signing = world.keys.hold();
                let running = agent.start(&with(PRESENT, &["--json"]));
                world.await_status(&["issuing"]);
                world.cancel(&id);
                let request = running.id.clone();
                let ended = match then {
                    Then::Signed => {
                        signing.send(()).unwrap();
                        agent.check(running.wait(), 1)
                    }
                    Then::Resumed => {
                        running.kill();
                        signing.send(()).unwrap();
                        agent.run(&["collect", &request, "--json"], 1)
                    }
                    Then::Stopped => {
                        world.stop();
                        world.start();
                        agent.check(running.wait(), 1)
                    }
                };
                let (status, says, used) = match then {
                    Then::Stopped => ("interrupted", "the service stopped while it was signing the token", 1),
                    _ => ("denied", "the operator cancelled the voucher while the token was being signed", 0),
                };
                assert_eq!(ended.json()["status"], status, "{then:?}");
                assert!(ended.stderr.contains(says), "{then:?}: {}", ended.stderr);
                assert!(agent.kept().is_empty(), "{then:?}");
                assert_eq!((world.tokens(), world.standing(&id)), (0, (used, vec![])), "{then:?}");
                assert!(agent.run(PRESENT, 1).stderr.contains("voucher-cancelled"), "{then:?}");
            });
        }
    });
}

/// The command that presented the voucher learned that there is no token, and was stopped before it could say so. The submission, which holds the voucher, is gone by then.
#[test]
fn a_command_that_resumes_after_the_answer_still_says_what_became_of_the_voucher() {
    std::thread::scope(|scope| {
        for (stops, status, says) in [
            (false, "denied", "the operator cancelled the voucher while the token was being signed"),
            (true, "interrupted", "one use of the voucher is spent"),
        ] {
            scope.spawn(move || {
                let world = World::new();
                let (id, text) = world.voucher(1);
                let agent = world.agent_with(&text);
                let signing = world.keys.hold();
                // It cannot print its result.
                let (reader, writer) = full_pipe();
                let mut child = agent.command(&with(PRESENT, &["--json"])).stdout(writer).stderr(Stdio::null()).spawn().unwrap();
                world.await_status(&["issuing"]);
                if stops {
                    world.stop();
                    world.start();
                } else {
                    world.cancel(&id);
                    signing.send(()).unwrap();
                }
                let request = agent.kept().pop().unwrap();
                let deadline = Instant::now() + Duration::from_secs(20);
                while agent.files(&request) != SENT {
                    assert!(Instant::now() < deadline, "{status}: {:?}", agent.files(&request));
                    std::thread::sleep(Duration::from_millis(10));
                }
                std::thread::sleep(Duration::from_millis(100));
                assert!(child.try_wait().unwrap().is_none(), "{status}: it cannot say what it has learned");
                child.kill().unwrap();
                child.wait().unwrap();
                drop(reader);
                assert!(!holds(&agent.dir(&request), &text), "{status}");
                let resumed = agent.run(&["collect", &request, "--json"], 1);
                assert_eq!(resumed.json(), json!({ "id": request, "status": status }));
                assert!(resumed.stderr.contains(says), "{status}: {}", resumed.stderr);
                assert!(agent.kept().is_empty(), "{status}");
            });
        }
    });
}

const REQUEST_VOUCHER: &[&str] =
    &["request-voucher", "--template", "release", "--grant", "merge=wyrd-company/kynes", "--max-tokens", "5", "--valid-for", "8h"];

fn release_template(world: &World) {
    let mut proposed = release(5);
    proposed["grants"][0]["value"] = Value::Null;
    proposed["scope"] = json!("team");
    proposed["name"] = json!("release");
    let (status, entry) = world.operate(Method::POST, "/api/templates", Some(&proposed));
    assert_eq!(status, 201, "{entry}");
}

#[test]
fn request_voucher_collects_an_edited_voucher_and_can_restore_it_and_use_it_for_another_thread() {
    let world = World::new();
    release_template(&world);
    let agent = world.agent();
    let mut waiting = agent.start(&with(REQUEST_VOUCHER, &["--wait"]));
    waiting.await_line("An operator reviews it");
    let id = waiting.id.clone();
    let original = agent.file(&id, "voucher-original");
    let secret = original.strip_prefix("kynes-voucher.").unwrap();
    agent.vouchers.lock().unwrap().insert(secret.to_owned());
    assert_eq!(agent.files(&id), ["kind", "pickup-secret", "receipt.json", "service-url", "voucher-original"]);
    let body: Value = serde_json::from_str(&world.gate.submissions()[0]).unwrap();
    let hash = ring::digest::digest(&ring::digest::SHA256, original.as_bytes());
    assert_eq!(body["voucher-hash"], hash.as_ref().iter().map(|byte| format!("{byte:02x}")).collect::<String>());
    assert_eq!(body["requested-by"], json!({ "kind": "t3-thread", "id": LEAD }));
    assert_eq!(body["limits"], json!({ "max-tokens": 5, "valid-for-seconds": 28800 }));
    let mut approved = release(4);
    approved["lifetime-seconds"] = json!(3600);
    let (status, response) = world.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&approved));
    assert_eq!(status, 201, "{response}");
    let collected = agent.check(waiting.wait(), 0);
    assert!(collected.stdout.contains("Tokens used: 0 of 4"));
    assert!(collected.stdout.contains("--ttl 1h"));
    assert!(collected.stdout.contains("Voucher valid for 1h from approval"), "{}", collected.stdout);
    let decided = OffsetDateTime::parse(response["request"]["decided-at"].as_str().unwrap(), &Rfc3339).unwrap();
    let expiry = (decided + time::Duration::hours(1)).format(&Rfc3339).unwrap();
    assert!(collected.stdout.contains(&format!("Voucher expires: {expiry}")), "{}", collected.stdout);
    let file = agent.dir(&id).join("voucher");
    assert!(collected.stdout.contains(file.to_str().unwrap()));
    assert_eq!(agent.file(&id, "voucher"), format!("{original}\n"));
    for name in agent.files(&id) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(agent.dir(&id).join(&name)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    for (path, body) in world.gate.arrived.lock().unwrap().iter() {
        assert!(!body.contains(secret), "{path} received the voucher text");
    }
    world.assert_kept_out(&original);
    std::fs::remove_file(&file).unwrap();
    std::fs::write(agent.dir(&id).join("receipt.json"), "unreadable receipt").unwrap();
    assert_eq!(agent.file(&id, "kind"), "voucher");
    let again = agent.run(&["collect", &id, "--json"], 0).json();
    assert_eq!(again["voucher-file"], json!(file));
    assert_eq!(again["voucher"]["limits"]["max-tokens"], 4);
    assert_eq!(again["voucher"]["lifetime-seconds"], 3600);
    assert_eq!(agent.file(&id, "voucher").trim(), original);

    let issued = agent.run(&["request", "--voucher-file", file.to_str().unwrap(), "--as", "t3-thread:helper", "--json"], 0).json();
    let mut helper = world.agent();
    helper.env.insert("T3CODE_THREAD_ID".to_owned(), "helper".to_owned());
    let token = helper.run(&["verify", "--token-file", issued["token-file"].as_str().unwrap(), "--json"], 0).json();
    assert_eq!(
        token["grants"],
        json!([
            { "name": "operator", "value": "alice", "delegable": true },
            approved["grants"][0]
        ])
    );
    let time = |field: &str| OffsetDateTime::parse(token[field].as_str().unwrap(), &Rfc3339).unwrap();
    assert_eq!(time("expires") - time("issued"), time::Duration::hours(1));
    let voucher_id = response["voucher"]["id"].as_str().unwrap();
    assert_eq!(world.standing(voucher_id), one("live"));

    world.cancel(voucher_id);
    assert!(agent.run(&["collect", &id], 1).stderr.contains("cancelled the voucher"));
    assert!(!agent.dir(&id).exists());
}

#[test]
fn collecting_a_count_only_voucher_says_there_is_no_time_limit() {
    let world = World::new();
    let agent = world.agent();
    let accepted = agent.run(&["request-voucher", "--label", "Small request", "--json"], 0).json();
    let id = accepted["id"].as_str().unwrap();
    let mut approved = release(2);
    approved["limits"] = json!({ "max-tokens": 2 });
    let (status, response) = world.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&approved));
    assert_eq!(status, 201, "{response}");
    let output = agent.run(&["collect", id], 0);
    assert!(output.stdout.contains("Voucher has no time limit."), "{}", output.stdout);
    assert!(!output.stdout.contains("Voucher expires:"));
    assert!(!output.stdout.contains("Voucher valid for"));
}

#[test]
fn voucher_request_resends_only_its_hash_after_a_lost_reply_and_denial_removes_the_original() {
    let world = World::new();
    let agent = world.agent();
    world.gate.then([At::HoldAnswer]);
    let running = agent.start(&["request-voucher", "--label", "Small request"]);
    world.gate.await_arrival("/api/agent/requests");
    world.await_status(&["pending"]);
    let id = running.kill();
    let text = agent.file(&id, "voucher-original");
    agent.vouchers.lock().unwrap().insert(text.strip_prefix("kynes-voucher.").unwrap().to_owned());
    assert_eq!(agent.files(&id), ["kind", "pickup-secret", "service-url", "submission.json", "voucher-original"]);
    assert!(!agent.file(&id, "submission.json").contains(&text));
    let pending = agent.run(&["collect", &id, "--json"], 5).json();
    assert_eq!(pending, json!({"id": id, "status": "pending"}));
    assert_eq!(agent.files(&id), ["kind", "pickup-secret", "receipt.json", "service-url", "voucher-original"]);
    let requests = world.gate.submissions();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
    world.deny(&id);
    let denied = agent.run(&["collect", &id, "--json"], 1);
    assert_eq!(denied.json()["status"], "denied");
    assert!(denied.stderr.contains("there is no voucher"));
    assert!(!agent.dir(&id).exists());
    world.assert_kept_out(&text);
}

#[test]
fn a_voucher_pickup_does_not_write_a_file_for_the_wrong_kind_or_an_incomplete_answer() {
    let world = World::new();
    let agent = world.agent();
    let accepted = agent.run(&["request-voucher", "--label", "Small request", "--json"], 0).json();
    let id = accepted["id"].as_str().unwrap();
    let original = agent.file(id, "voucher-original");
    let mut incomplete = release(2);
    incomplete["operator"] = json!("alice");
    incomplete["tokens-used"] = json!(0);
    for answer in [
        json!({"status": "approved", "token": "kynes.alice.AAAA"}),
        json!({"status": "approved", "voucher": incomplete}),
        json!({"status": "denied", "voucher": incomplete}),
        json!({"status": "revoked"}),
    ] {
        world.gate.then([At::Answer(200, answer.to_string())]);
        let ended = agent.run(&["collect", id, "--json"], 3);
        assert!(ended.stdout.is_empty());
        assert_eq!(agent.files(id), ["kind", "pickup-secret", "receipt.json", "service-url", "voucher-original"]);
        assert_eq!(agent.file(id, "voucher-original"), original);
    }
}

#[test]
fn the_request_writes_only_the_hash_to_the_submission_and_sends_no_voucher_text() {
    let world = World::new();
    let agent = world.agent();
    world.gate.then([At::HoldRequest]);
    let running = agent.start(&["request-voucher", "--label", "Small request"]);
    world.gate.await_arrival("/api/agent/requests");
    let id = running.kill();
    let original = agent.file(&id, "voucher-original");
    let wire = &world.gate.submissions()[0];
    let secret = original.strip_prefix("kynes-voucher.").unwrap();
    assert!(!wire.contains(secret), "voucher material reached the service before presentation");
    assert_eq!(*wire, agent.file(&id, "submission.json"), "a retry sends this exact body");
    let digest = ring::digest::digest(&ring::digest::SHA256, original.as_bytes());
    let hash: String = digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(serde_json::from_str::<Value>(wire).unwrap()["voucher-hash"], hash);
    assert_eq!(world.requests().len(), 0);
}
