//! The end-to-end test signs in through the stand-in provider, signs a token and tests delegation, persistence and revocation. It then uses a client that signs with a certificate from OpenBao's SSH CA to request a token, approve it through the operator's HTTP interface and collect it with the built `kynes` binary.
//!
//! It needs the stack, so it is ignored by default: `task stack:up`, then `task test:stack`. It can run again against the same stack: the keypair is created once, and each run uses holder identities of its own.

#[path = "support/ssh.rs"]
mod ssh;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, ORIGIN, SET_COOKIE};
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use ssh::Identity;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const OPERATOR: &str = "boblangley";
const REPOSITORY: &str = "wyrd-company/kynes";
const DIRECTIVE: &str = "Do not merge until CI is green";
const LABEL: &str = "Kynes release night";

fn variable(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|value| !value.is_empty()).unwrap_or_else(|| default.to_owned())
}

/// The running stack, and a browser's cookies for it.
struct Stack {
    url: String,
    client: reqwest::Client,
    scratch: tempfile::TempDir,
}

impl Stack {
    fn new() -> Stack {
        kynes::config::vault::ensure_tls_provider();
        let url = format!("http://127.0.0.1:{}", variable("KYNES_STACK_PORT", "7470"));
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        // The command line reads this file, and no other: not the user's or the system's.
        std::fs::write(scratch.path().join("client.yml"), format!("service-url: {url}\n")).unwrap();
        Stack { url, client, scratch }
    }

    async fn healthy(&self) -> bool {
        match self.client.get(format!("{}/healthz", self.url)).send().await {
            Ok(response) => answer(response).await == (StatusCode::OK, json!({ "status": "ok" })),
            Err(_) => false,
        }
    }

    /// Waits for Docker's built-in container `HEALTHCHECK` to report `healthy` on the Kynes container.
    async fn wait_container_healthy(&self) {
        let compose = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack/compose.yml");
        let id = Command::new("docker")
            .args(["compose", "--file"])
            .arg(&compose)
            .args(["ps", "-q", "kynes"])
            .output()
            .expect("docker compose ps runs");
        assert!(id.status.success(), "docker compose ps failed: {}", String::from_utf8_lossy(&id.stderr));
        let container_id = String::from_utf8(id.stdout).unwrap().trim().to_owned();
        assert!(!container_id.is_empty(), "kynes container is not running");
        let mut last_status = String::new();
        for _ in 0..60 {
            let out = Command::new("docker")
                .args(["inspect", "--format", "{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}", &container_id])
                .output()
                .expect("docker inspect runs");
            assert!(out.status.success(), "docker inspect failed: {}", String::from_utf8_lossy(&out.stderr));
            last_status = String::from_utf8(out.stdout).unwrap().trim().to_owned();
            if last_status == "healthy" {
                return;
            }
            assert_ne!(last_status, "none", "kynes image defines no Docker HEALTHCHECK");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        panic!("Kynes container {container_id} did not become healthy within 60 seconds (last status: {last_status:?})");
    }

    /// Signs in through the stand-in provider as the user whose subject is `subject`, as a browser does: `/auth/login`, the provider's page that asks which user, the provider's redirect back, and the callback. Returns the callback's answer: where it sends the browser, and the session cookie if it set one.
    async fn sign_in(&self, subject: &str) -> (String, Option<String>) {
        let login = self.client.get(format!("{}/auth/login", self.url)).send().await.unwrap();
        assert_eq!(login.status(), StatusCode::SEE_OTHER, "/auth/login sends the browser to the provider");
        let flow = cookie(&login, "kynes_sign_in").expect("/auth/login sets the sign-in cookie");
        let authorize = location(&login);

        let page = self.client.get(&authorize).send().await.unwrap();
        assert_eq!(page.status(), StatusCode::OK, "the provider asks which user signs in");
        let page = page.text().await.unwrap();
        assert!(page.contains("stand-in-boblangley") && page.contains("stand-in-user"), "both users are offered: {page}");
        let link = page
            .split("href=\"?")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap().replace("&amp;", "&"))
            .find(|link| link.ends_with(&format!("login_hint={subject}")))
            .unwrap_or_else(|| panic!("no link for {subject}: {page}"));
        let base = authorize.split('?').next().unwrap();
        let back = self.client.get(format!("{base}?{link}")).send().await.unwrap();
        assert_eq!(back.status(), StatusCode::SEE_OTHER);
        let callback = location(&back);
        assert!(callback.starts_with(&format!("{}/auth/callback?", self.url)), "the provider sends the browser back to Kynes: {callback}");

        let done = self.client.get(&callback).header(COOKIE, flow).send().await.unwrap();
        assert_eq!(done.status(), StatusCode::SEE_OTHER);
        (location(&done), cookie(&done, "kynes_session"))
    }

    async fn get(&self, path: &str, session: &str) -> (StatusCode, Value) {
        let response = self.client.get(format!("{}{path}", self.url)).header(COOKIE, session).send().await.unwrap();
        answer(response).await
    }

    async fn public(&self, path: &str) -> (StatusCode, Value) {
        answer(self.client.get(format!("{}{path}", self.url)).send().await.unwrap()).await
    }

    /// A request that changes state, from the service's own origin, as the web interface sends it.
    async fn post(&self, path: &str, session: &str, body: &Value) -> (StatusCode, Value) {
        let response = self
            .client
            .post(format!("{}{path}", self.url))
            .header(COOKIE, session)
            .header(ORIGIN, &self.url)
            .header("Kynes-Operator", OPERATOR)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        answer(response).await
    }

    /// Runs the built `kynes` binary with `args`, `token` in `KYNES_TOKEN` and `environment`, and nothing else from this process's environment.
    fn kynes(&self, args: &[&str], token: &str, environment: &[(&str, &str)]) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command
            .args(args)
            .arg("--config")
            .arg(self.scratch.path().join("client.yml"))
            .env_clear()
            .env("HOME", self.scratch.path())
            .env("KYNES_TOKEN", token)
            .envs(environment.iter().copied());
        let output = command.output().unwrap();
        Run {
            code: output.status.code().expect("kynes exited"),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    /// Calls the stack's OpenBao, as whoever has `token`.
    async fn openbao(&self, path: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
        let url = format!("http://127.0.0.1:{}/v1/{path}", variable("KYNES_STACK_BAO_PORT", "7472"));
        let request = match body {
            Some(body) => self.client.post(url).header(CONTENT_TYPE, "application/json").body(body.to_string()),
            None => self.client.get(url),
        };
        let request = token.into_iter().fold(request, |request, token| request.header("X-Vault-Token", token));
        answer(request.send().await.unwrap()).await
    }

    /// Makes a key, and has OpenBao's SSH CA certify it as the local client's own AppRole may. Returns the `ssh-identity` that selects it.
    async fn certified_key(&self) -> String {
        let compose = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack/compose.yml");
        let secret_id = Command::new("docker")
            .args(["compose", "--file"])
            .arg(compose)
            .args(["run", "--rm", "--no-deps", "-T", "--entrypoint", "cat", "setup", "/secrets/client-secret-id"])
            .output()
            .expect("docker compose reads the local client's AppRole secret id");
        assert!(secret_id.status.success() && !secret_id.stdout.is_empty(), "the stack must provision the client AppRole");
        let secret_id = String::from_utf8(secret_id.stdout).unwrap();
        let login = json!({ "role_id": "kynes-stack-client", "secret_id": secret_id.trim() });
        let (status, login) = self.openbao("auth/approle/login", None, Some(login)).await;
        assert_eq!(status, StatusCode::OK, "the client's AppRole signs in");
        let token = login["auth"]["client_token"].as_str().unwrap();

        let key = Identity::random();
        let sign = json!({ "public_key": key.line(), "valid_principals": "local-workspace" });
        let (status, signed) = self.openbao("ssh/sign/kynes-client", Some(token), Some(sign)).await;
        assert_eq!(status, StatusCode::OK, "{signed}");
        let file = self.scratch.path().join("client-key");
        std::fs::write(&file, key.file()).unwrap();
        std::fs::write(self.scratch.path().join("client-key-cert.pub"), signed["data"]["signed_key"].as_str().unwrap()).unwrap();
        format!("cert-file:{}", file.display())
    }

    /// `kynes verify --json` with `args`, which must exit with `code`. Returns the result.
    fn verify(&self, token: &str, args: &[&str], environment: &[(&str, &str)], code: i32) -> Value {
        let mut all = vec!["verify", "--json"];
        all.extend_from_slice(args);
        let run = self.kynes(&all, token, environment);
        assert_eq!(run.code, code, "kynes {} exited {}: {}{}", all.join(" "), run.code, run.stdout, run.stderr);
        serde_json::from_str(&run.stdout).unwrap_or_else(|_| panic!("not JSON: {}", run.stdout))
    }

    /// Replaces the Kynes container with a new one from the same image, and waits until it answers.
    async fn recreate_kynes(&self) {
        let compose = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack/compose.yml");
        let status = Command::new("docker")
            .args(["compose", "--file"])
            .arg(&compose)
            .args(["up", "--detach", "--force-recreate", "--no-deps", "kynes"])
            .status()
            .expect("docker runs");
        assert!(status.success(), "docker compose recreated the Kynes container");
        for _ in 0..60 {
            if self.healthy().await {
                return;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        panic!("Kynes did not answer /healthz within 60 seconds of being recreated");
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn location(response: &Response) -> String {
    response.headers().get(LOCATION).and_then(|value| value.to_str().ok()).expect("a Location header").to_owned()
}

/// The `name=value` pair of the cookie `name` that `response` sets with a value.
fn cookie(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .map(|set| set.split(';').next().unwrap().to_owned())
        .find(|pair| pair.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')).is_some_and(|value| !value.is_empty()))
}

async fn answer(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = response.text().await.unwrap();
    (status, serde_json::from_str(&body).unwrap_or(Value::String(body)))
}

fn time(value: &Value) -> OffsetDateTime {
    OffsetDateTime::parse(value.as_str().unwrap_or_else(|| panic!("not a time: {value}")), &Rfc3339).unwrap()
}

/// Asserts that `value`, a time, is `expected` from now, give or take two minutes.
fn assert_in(value: &Value, expected: time::Duration) {
    let off = time(value) - (OffsetDateTime::now_utc() + expected);
    assert!(off.abs() < time::Duration::minutes(2), "{value} is not {expected} from now");
}

/// The grants of a verification result, as `name=value` and whether each is delegable.
fn grants(result: &Value) -> BTreeMap<String, bool> {
    result["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|grant| {
            (format!("{}={}", grant["name"].as_str().unwrap(), grant["value"].as_str().unwrap()), grant["delegable"] == json!(true))
        })
        .collect()
}

fn directives(result: &Value) -> Vec<(String, String)> {
    result["directives"]
        .as_array()
        .unwrap()
        .iter()
        .map(|directive| (directive["text"].as_str().unwrap().to_owned(), directive["by"].as_str().unwrap().to_owned()))
        .collect()
}

#[tokio::test]
#[ignore = "needs the local stack: task stack:up, then task test:stack"]
async fn the_acceptance_scenario_runs_against_the_image() {
    let stack = Stack::new();
    assert!(stack.healthy().await, "the stack answers at {}: start it with `task stack:up`", stack.url);
    stack.wait_container_healthy().await;
    let page = stack.client.get(format!("{}/", stack.url)).send().await.unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    assert!(page.text().await.unwrap().contains("<div id=\"root\">"), "the image serves the embedded web interface");

    // A person without the operator claim is refused.
    let (refused, session) = stack.sign_in("stand-in-user").await;
    assert_eq!(refused, "/sign-in?refused=missing-claim&claim=operator");
    assert_eq!(session, None);

    // Bob signs in and creates his keypair. On a stack used before, he has one already.
    let (home, session) = stack.sign_in(&format!("stand-in-{OPERATOR}")).await;
    assert_eq!(home, "/");
    let session = session.expect("signing in sets the session cookie");
    let (status, me) = stack.get("/api/me", &session).await;
    assert_eq!((status, &me["operator"]), (StatusCode::OK, &json!(OPERATOR)), "{me}");
    let (status, created) = stack.post("/api/key", &session, &json!({})).await;
    let public_key = match status {
        StatusCode::CREATED => created["public-key"].as_str().unwrap().to_owned(),
        StatusCode::CONFLICT if me["has-keypair"] == json!(true) => me["public-key"].as_str().unwrap().to_owned(),
        _ => panic!("creating the keypair answered {status}: {created}"),
    };
    let (status, published) = stack.public(&format!("/api/public/operators/{OPERATOR}")).await;
    assert_eq!((status, published["public-key"].as_str()), (StatusCode::OK, Some(public_key.as_str())), "anyone can fetch the public key");

    // He creates the scenario's token for a T3 Code thread. Each run has threads of its own.
    let run = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let first = format!("e2e-first-{run}");
    let second = format!("e2e-second-{run}");
    let expires = OffsetDateTime::now_utc() + time::Duration::hours(24);
    let request = json!({
        "label": LABEL,
        "subject": { "kind": "t3-thread", "id": first },
        "operator-choice": { "delegable": true },
        "grants": [
            { "name": "merge", "value": REPOSITORY, "delegable": true },
            { "name": "release", "value": REPOSITORY, "delegable": false },
        ],
        "directives": [DIRECTIVE],
        "expires-at": expires.replace_nanosecond(0).unwrap().format(&Rfc3339).unwrap(),
    });
    let (status, entry) = stack.post("/api/tokens", &session, &request).await;
    assert_eq!(status, StatusCode::CREATED, "{entry}");
    assert_eq!(entry["state"], json!("live"));
    let id = entry["id"].as_str().unwrap().to_owned();
    let token = entry["token"].as_str().unwrap().to_owned();

    // The first thread verifies it, its identity detected from the environment as in a T3 Code thread.
    let in_first: &[(&str, &str)] = &[("T3CODE_THREAD_ID", &first)];
    let merge = format!("merge={REPOSITORY}");
    let release = format!("release={REPOSITORY}");
    let operator = format!("operator={OPERATOR}");
    let asked = ["--grant", &merge, "--grant", &release, "--grant", &operator];
    let result = stack.verify(&token, &asked, in_first, 0);
    assert_eq!(result["valid"], json!(true), "{result}");
    assert_eq!(result["operator"], json!(OPERATOR));
    assert_eq!(result["label"], json!(LABEL));
    assert_eq!(result["subject"], json!(format!("t3-thread:{first}")));
    assert_eq!((result["holder-checked"].clone(), result["revocation-checked"].clone()), (json!(true), json!(true)));
    assert!(result["asked"].as_array().unwrap().iter().all(|grant| grant["held"] == json!(true)), "{result}");
    let expected = BTreeMap::from([(operator.clone(), true), (merge.clone(), true), (release.clone(), false)]);
    assert_eq!(grants(&result), expected);
    assert_eq!(directives(&result), vec![(DIRECTIVE.to_owned(), "operator".to_owned())]);
    assert_in(&result["expires"], time::Duration::hours(24));

    // It delegates merge to the second thread for two hours.
    let attenuated = stack.kynes(&["attenuate", "--to", &format!("t3-thread:{second}"), "--keep", &merge, "--ttl", "2h"], &token, in_first);
    assert_eq!(attenuated.code, 0, "{}", attenuated.stderr);
    let delegated = attenuated.stdout.trim().to_owned();
    assert!(delegated.starts_with(&format!("kynes.{OPERATOR}.")), "{delegated}");

    // The second thread, stating its identity, sees boblangley's grant of merge and the first thread's delegation, and the directive.
    let as_second = format!("t3-thread:{second}");
    let result = stack.verify(&delegated, &["--as", &as_second, "--grant", &merge], &[], 0);
    assert_eq!((result["valid"].clone(), result["operator"].clone()), (json!(true), json!(OPERATOR)), "{result}");
    assert_eq!(result["recipient"], json!(as_second));
    let delegation = &result["delegations"][0];
    assert_eq!(
        (delegation["from"].as_str().unwrap(), delegation["to"].as_str().unwrap()),
        (format!("t3-thread:{first}").as_str(), as_second.as_str())
    );
    assert_eq!(grants(&result), BTreeMap::from([(merge.clone(), true)]));
    assert_eq!(directives(&result), vec![(DIRECTIVE.to_owned(), "operator".to_owned())]);
    assert_in(&result["expires"], time::Duration::hours(2));

    // Asked whether it may release, it finds it holds no release grant: exit 4.
    let result = stack.verify(&delegated, &["--as", &as_second, "--grant", &release], &[], 4);
    assert_eq!(result["valid"], json!(true));
    assert_eq!(result["asked"], json!([{ "name": "release", "value": REPOSITORY, "held": false }]));

    // A new container from the same image keeps the keypair, the live token and the session.
    stack.recreate_kynes().await;
    let (status, me) = stack.get("/api/me", &session).await;
    assert_eq!(status, StatusCode::OK, "the session survives, its cookie key being in OpenBao: {me}");
    assert_eq!(me["public-key"], json!(public_key));
    let (status, live) = stack.get("/api/tokens", &session).await;
    assert_eq!(status, StatusCode::OK);
    let listed = live["tokens"].as_array().unwrap().iter().find(|entry| entry["id"] == json!(id));
    assert_eq!(listed.map(|entry| entry["state"].clone()), Some(json!("live")), "the token is in the live list: {live}");
    stack.verify(&token, &asked, in_first, 0);
    stack.verify(&delegated, &["--as", &as_second, "--grant", &merge], &[], 0);

    // Bob revokes the token. Both threads' tokens now fail.
    let (status, revoked) = stack.post(&format!("/api/tokens/{id}/revoke"), &session, &json!({})).await;
    assert_eq!((status, revoked["state"].clone()), (StatusCode::OK, json!("revoked")), "{revoked}");
    let (status, list) = stack.public("/api/public/revocations").await;
    assert_eq!(status, StatusCode::OK);
    assert!(!list["revoked"].as_array().unwrap().is_empty(), "{list}");
    let (_, live) = stack.get("/api/tokens", &session).await;
    assert!(live["tokens"].as_array().unwrap().iter().all(|entry| entry["id"] != json!(id)), "a revoked token leaves the live list");
    let result = stack.verify(&token, &asked, in_first, 1);
    assert_eq!((result["valid"].clone(), result["reason"].clone()), (json!(false), json!("revoked")), "{result}");
    let result = stack.verify(&delegated, &["--as", &as_second, "--grant", &merge], &[], 1);
    assert_eq!((result["valid"].clone(), result["reason"].clone()), (json!(false), json!("revoked")), "{result}");

    // A script with no trusted key cannot put even a well-formed proposal in Bob's queue.
    let before = stack.get("/api/requests", &session).await;
    assert_eq!(before.0, StatusCode::OK);
    let mut anonymous = request.clone();
    anonymous["kind"] = json!("token");
    anonymous["pickup-hash"] = json!(format!("{run:064x}"));
    let response = stack
        .client
        .post(format!("{}/api/agent/requests", stack.url))
        .header(CONTENT_TYPE, "application/json")
        .body(anonymous.to_string())
        .send()
        .await
        .unwrap();
    let (status, refused) = answer(response).await;
    assert_eq!((status, &refused["code"]), (StatusCode::UNAUTHORIZED, &json!("client-unauthorized")));
    assert_eq!(stack.get("/api/requests", &session).await, before);

    // The first thread can also ask for a token made out to the second thread.
    // It signs with a certificate from OpenBao, which counts once Bob trusts that CA. On a stack used before, he does already.
    let identity = stack.certified_key().await;
    let requester = [("T3CODE_THREAD_ID", first.as_str()), ("KYNES_SSH_IDENTITY", identity.as_str())];
    let (status, ca) = stack.openbao("ssh/public_key", None, None).await;
    assert_eq!(status, StatusCode::OK, "OpenBao publishes the CA's public key to anyone");
    let trusted = stack.get("/api/client-cas", &session).await.1["client-cas"].as_array().unwrap().len();
    if trusted == 0 {
        assert_eq!(stack.kynes(&["templates"], "", &requester).code, 2, "nobody trusts the CA yet");
        let body = json!({ "label": "Stack workspaces", "public-key": ca, "allowed-principals": ["local-workspace"] });
        let (status, added) = stack.post("/api/client-cas", &session, &body).await;
        assert_eq!(status, StatusCode::CREATED, "{added}");
    }
    // The service in the image fetches a CA over HTTPS alone.
    let (status, refused) = stack.post("/api/client-cas", &session, &json!({ "label": "x", "url": "http://127.0.0.1:1/ca" })).await;
    assert_eq!((status, &refused["field"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("url")));
    let submitted =
        stack.kynes(&["request", "--json", "--as", &as_second, "--label", LABEL, "--grant", &merge, "--ttl", "2h"], "", &requester);
    assert_eq!(submitted.code, 0, "{}", submitted.stderr);
    let receipt: Value = serde_json::from_str(&submitted.stdout).unwrap();
    let request_id = receipt["id"].as_str().unwrap();
    let review_url = format!("{}/requests/{request_id}", stack.url);
    assert_eq!(receipt["review-url"], json!(review_url));
    assert_eq!(receipt["status"], json!("pending"));
    let pending = stack.kynes(&["collect", request_id], "", &requester);
    assert_eq!(pending.code, 5, "{}", pending.stderr);
    assert!(pending.stderr.contains(&review_url));

    let path = format!("/api/requests/{request_id}");
    let (status, review) = stack.get(&path, &session).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(review["client"], json!("local-workspace"));
    assert_eq!(review["requested"]["subject"], json!({ "kind": "t3-thread", "id": second }));
    let mut approved = review["requested"].clone();
    approved["directives"] = json!([DIRECTIVE]);
    let (status, decision) = stack.post(&format!("{path}/approve"), &session, &approved).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(decision["request"]["status"], json!("approved"));

    let collected = stack.kynes(&["collect", request_id, "--wait", "--timeout", "30s", "--json"], "", &requester);
    assert_eq!(collected.code, 0, "{}", collected.stderr);
    let outcome: Value = serde_json::from_str(&collected.stdout).unwrap();
    assert_eq!(outcome["status"], json!("approved"));
    let token_file = Path::new(outcome["token-file"].as_str().unwrap());
    let collected_token = std::fs::read_to_string(token_file).unwrap();
    assert!(decision["token"]["token"].as_str() == Some(collected_token.trim()), "the client collected the signed token");
    let result = stack.verify(collected_token.trim(), &[], in_first, 1);
    assert_eq!(result["reason"], json!("not-holder"));
    let result = stack.verify(collected_token.trim(), &["--as", &as_second, "--grant", &merge], &[], 0);
    assert_eq!(result["recipient"], json!(as_second));
    assert_eq!(directives(&result), vec![(DIRECTIVE.to_owned(), "operator".to_owned())]);

    std::fs::remove_file(token_file).unwrap();
    let collected_again = stack.kynes(&["collect", request_id], "", &requester);
    assert_eq!(collected_again.code, 0, "{}", collected_again.stderr);
    assert!(std::fs::read_to_string(token_file).unwrap() == collected_token, "the same token can be collected after losing its file");

    let token_id = decision["token"]["id"].as_str().unwrap();
    let (status, _) = stack.post(&format!("/api/tokens/{token_id}/revoke"), &session, &json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let revoked = stack.kynes(&["collect", request_id], "", &requester);
    assert_eq!(revoked.code, 1, "{}", revoked.stderr);
    assert!(revoked.stderr.contains("revoked"));
    assert!(!token_file.exists());

    let submitted = stack.kynes(&["request", "--json", "--label", "Request to deny", "--grant", &merge, "--ttl", "2h"], "", &requester);
    assert_eq!(submitted.code, 0, "{}", submitted.stderr);
    let receipt: Value = serde_json::from_str(&submitted.stdout).unwrap();
    let request_id = receipt["id"].as_str().unwrap();
    let (status, _) = stack.post(&format!("/api/requests/{request_id}/deny"), &session, &json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let denied = stack.kynes(&["collect", request_id], "", &requester);
    assert_eq!(denied.code, 1, "{}", denied.stderr);
    assert!(denied.stderr.contains("denied"));

    // A machine without a CA enrolls its key. Bob compares the fingerprint, approves it, and later revokes it for good.
    let key = Identity::random();
    let file = stack.scratch.path().join("enrolled-key");
    std::fs::write(&file, key.file()).unwrap();
    let identity = format!("file:{}", file.display());
    let machine = [("T3CODE_THREAD_ID", first.as_str()), ("KYNES_SSH_IDENTITY", identity.as_str())];
    let enrolled = stack.kynes(&["enroll", "--label", "build-box"], "", &machine);
    assert_eq!(enrolled.code, 0, "{}", enrolled.stderr);
    assert!(enrolled.stdout.contains(&key.fingerprint()) && enrolled.stdout.contains("pending"), "{}", enrolled.stdout);
    assert_eq!(stack.kynes(&["templates"], "", &machine).code, 2, "a pending key is not trusted");
    let keys = stack.get("/api/client-keys", &session).await.1;
    let entry = keys["client-keys"].as_array().unwrap().iter().find(|entry| entry["fingerprint"] == json!(key.fingerprint())).unwrap();
    let decide = |decision: &str| format!("/api/client-keys/{}/{decision}", entry["id"].as_str().unwrap());
    let (status, approved) = stack.post(&decide("approve"), &session, &json!({ "label": "build-box" })).await;
    assert_eq!((status, &approved["status"]), (StatusCode::OK, &json!("approved")));
    assert_eq!(stack.kynes(&["enroll", "--wait"], "", &machine).code, 0);
    let listed = stack.kynes(&["templates"], "", &machine);
    assert_eq!(listed.code, 0, "{}", listed.stderr);
    assert_eq!(stack.post(&decide("revoke"), &session, &json!({})).await.0, StatusCode::OK);
    assert_eq!(stack.kynes(&["templates"], "", &machine).code, 2);
    assert_eq!(stack.kynes(&["enroll"], "", &machine).code, 1, "a revoked key never enrolls again");
}
