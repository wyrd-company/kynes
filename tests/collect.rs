//! `kynes request`, `kynes request --wait` and `kynes collect`, run as an agent runs them against the real service, with the operator's part done through its HTTP interface. Between the two is a gate that loses, holds or replaces what passes, and the service can be stopped at each step of signing.
//!
//! Each test covers ways these commands can end: the exit code, what is left in the state directory and what the database holds.

#[path = "collect/enroll.rs"]
mod enroll;
mod support;
#[path = "collect/vouchers.rs"]
mod vouchers;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::server::custody::{BoxFuture, Custody, CustodyError, Memory, SignError, Signed, ToSign};
use kynes::server::store::{FILE_NAME, Store};
use kynes::server::{Clock, Service, router};
use kynes::token::PublicKey;
use reqwest::{Method, Url};
use serde_json::{Value, json};
use support::OpenApi;
use support::ssh::{Identity, approve_in};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::runtime::Runtime;

const COOKIE_KEY: &str = "a cookie key for the tests, at least 32 bytes";
const LEAD: &str = "lead-thread";

fn fixed(text: &str) -> Secret {
    Secret { source: SecretSource::Value(SecretString::new(text.to_owned())), dir: Default::default() }
}

/// What the agent's machine signs with.
static KEY: LazyLock<Identity> = LazyLock::new(|| Identity::plain(1));

/// A part of its private key file that holds the private key, which no command prints.
static PRIVATE: LazyLock<String> = LazyLock::new(|| KEY.file().lines().nth(3).unwrap().to_owned());

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

// The service.

/// A step of signing at which the service can be stopped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Signing,
    Signed,
}

/// Keys in memory that outlive a stop of the service, as OpenBao's do, and a signature that never returns when the test says so.
#[derive(Default)]
struct Keys {
    memory: Memory,
    signed: AtomicUsize,
    stop_at: Mutex<Option<(Step, mpsc::Sender<()>)>>,
    held: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl Keys {
    /// The next signature gets as far as `step` and no further. The receiver hears when it is there.
    fn stop_at(&self, step: Step) -> mpsc::Receiver<()> {
        let (sender, receiver) = mpsc::channel();
        *self.stop_at.lock().unwrap() = Some((step, sender));
        receiver
    }

    /// The next signature waits until the sender says to go on.
    fn hold(&self) -> tokio::sync::oneshot::Sender<()> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        *self.held.lock().unwrap() = Some(receiver);
        sender
    }

    async fn reach(&self, step: Step) {
        let reached = self.stop_at.lock().unwrap().take_if(|(at, _)| *at == step);
        if let Some((_, sender)) = reached {
            sender.send(()).unwrap();
            std::future::pending::<()>().await;
        }
    }
}

impl Custody for Keys {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        self.memory.create(operator)
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a ToSign, clock: &'a Clock) -> BoxFuture<'a, Result<Signed, SignError>> {
        Box::pin(async move {
            self.reach(Step::Signing).await;
            let held = self.held.lock().unwrap().take();
            if let Some(held) = held {
                held.await.unwrap();
            }
            let signed = self.memory.sign(operator, request, clock).await;
            self.signed.fetch_add(1, Ordering::SeqCst);
            self.reach(Step::Signed).await;
            signed
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        self.memory.check()
    }
}

/// The service on a runtime of its own, so that dropping the runtime stops it as a kill does: whatever it was doing ends there.
struct Running {
    runtime: Runtime,
    address: SocketAddr,
}

/// The service, the gate in front of it and an operator.
struct World {
    state: TempDir,
    keys: Arc<Keys>,
    running: Mutex<Option<Running>>,
    gate: Gate,
    runtime: Runtime,
}

impl World {
    /// A running service with a keypair for the operator `alice`.
    fn new() -> World {
        let runtime = Runtime::new().unwrap();
        let world =
            World { state: tempfile::tempdir().unwrap(), keys: Arc::default(), running: Mutex::default(), gate: Gate::start(), runtime };
        world.start();
        let (status, body) = world.operate(Method::POST, "/api/key", None);
        assert_eq!(status, 201, "{body}");
        world
    }

    fn start(&self) {
        let runtime = Runtime::new().unwrap();
        // The store of a service that was just stopped lets go of the directory once its last statement has ended.
        let deadline = Instant::now() + Duration::from_secs(10);
        let store = loop {
            match Store::open(self.state.path()) {
                Ok(store) => break store,
                Err(error) => assert!(Instant::now() < deadline, "{error}"),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        approve_in(store.path(), &KEY, "workspace");
        let public_url = Url::parse(&self.gate.url).unwrap();
        let service = Service::new(store, self.keys.clone(), Sessions::new(fixed(COOKIE_KEY), &public_url));
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let address = listener.local_addr().unwrap();
        runtime.spawn(async move { axum::serve(listener, router(Arc::new(service))).await });
        *self.gate.service.lock().unwrap() = Some(address);
        *self.running.lock().unwrap() = Some(Running { runtime, address });
    }

    /// Stops the service at once, wherever it is.
    fn stop(&self) {
        *self.gate.service.lock().unwrap() = None;
        self.running.lock().unwrap().take().unwrap().runtime.shutdown_background();
    }

    /// Calls the service as the operator `alice`, past the gate. The status is 0 when the service stops before it answers.
    fn operate(&self, method: Method, path: &str, body: Option<&Value>) -> (u16, Value) {
        let address = self.running.lock().unwrap().as_ref().unwrap().address;
        let sessions = Sessions::new(fixed(COOKIE_KEY), &Url::parse(&self.gate.url).unwrap());
        let now = OffsetDateTime::now_utc();
        self.runtime.block_on(async {
            let cookie = sessions.start("alice", now).await.unwrap();
            let response = client()
                .request(method, format!("http://{address}{path}"))
                .header("Cookie", cookie.to_str().unwrap().split(';').next().unwrap())
                .header("Origin", &self.gate.url)
                .header("Kynes-Operator", "alice")
                .header("Content-Type", "application/json")
                .body(body.map(Value::to_string).unwrap_or_default())
                .send()
                .await;
            let Ok(response) = response else { return (0, Value::Null) };
            (response.status().as_u16(), serde_json::from_slice(&response.bytes().await.unwrap()).unwrap_or(Value::Null))
        })
    }

    /// Every request of every operator and status, by id.
    fn requests(&self) -> BTreeMap<String, String> {
        let connection = rusqlite::Connection::open(self.state.path().join(FILE_NAME)).unwrap();
        let mut statement = connection.prepare("SELECT id, status FROM requests").unwrap();
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    fn tokens(&self) -> i64 {
        let connection = rusqlite::Connection::open(self.state.path().join(FILE_NAME)).unwrap();
        connection.query_row("SELECT count(*) FROM tokens", [], |row| row.get::<_, i64>(0)).unwrap()
    }

    /// Has every token end a day ago. The service's clock is not moved, because the client signs by its own.
    fn expire_tokens(&self) {
        let connection = rusqlite::Connection::open(self.state.path().join(FILE_NAME)).unwrap();
        let ended = OffsetDateTime::now_utc().unix_timestamp() - 86_400;
        assert!(connection.execute("UPDATE tokens SET expires = ?1", [ended]).unwrap() > 0);
    }

    /// Approves the request as it was proposed.
    fn approve(&self, id: &str) -> (u16, Value) {
        let (status, entry) = self.operate(Method::GET, &format!("/api/requests/{id}"), None);
        assert_eq!(status, 200, "{entry}");
        self.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&entry["requested"]))
    }

    fn deny(&self, id: &str) {
        let (status, body) = self.operate(Method::POST, &format!("/api/requests/{id}/deny"), None);
        assert_eq!(status, 200, "{body}");
    }

    /// Sends the first submission again, as it was, from the agent's client.
    fn submit_again(&self) -> (u16, Value) {
        let address = self.running.lock().unwrap().as_ref().unwrap().address;
        self.runtime.block_on(async {
            let body = self.gate.submissions()[0].clone();
            let now = OffsetDateTime::now_utc().unix_timestamp();
            let proof = KEY.headers("POST", &self.gate.url, "/api/agent/requests", body.as_bytes(), now);
            let request = client().post(format!("http://{address}/api/agent/requests"));
            let request = proof.into_iter().fold(request, |request, (name, value)| request.header(name, value));
            let response = request.header("Content-Type", "application/json").body(body).send().await.unwrap();
            (response.status().as_u16(), serde_json::from_slice(&response.bytes().await.unwrap()).unwrap())
        })
    }

    fn fail_storing(&self, fail: bool) {
        let connection = rusqlite::Connection::open(self.state.path().join(FILE_NAME)).unwrap();
        let sql = if fail {
            "CREATE TRIGGER fail_token_insert BEFORE INSERT ON tokens BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        } else {
            "DROP TRIGGER fail_token_insert;"
        };
        connection.execute_batch(sql).unwrap();
    }

    fn agent(&self) -> Agent {
        Agent::new(&self.gate.url)
    }
}

fn client() -> reqwest::Client {
    kynes::config::vault::ensure_tls_provider();
    reqwest::Client::builder().no_proxy().build().unwrap()
}

// The gate.

/// What happens to one request at the gate.
#[derive(Clone, Debug)]
enum At {
    /// It reaches the service, and the answer comes back.
    Pass,
    /// It never reaches the service, and the connection closes.
    LoseRequest,
    /// It reaches the service, and the connection closes in place of the answer.
    LoseAnswer,
    /// It reaches the service, and its answer is held for good.
    HoldAnswer,
    /// It is held for good.
    HoldRequest,
    /// It never reaches the service, and this is answered: a status and a body.
    Answer(u16, String),
}

/// Stands between the command and the service, as a network and a proxy do.
struct Gate {
    url: String,
    address: SocketAddr,
    /// Where the service is, or `None` while it is stopped.
    service: Arc<Mutex<Option<SocketAddr>>>,
    /// What happens to the next requests, one each. Every later one passes.
    next: Arc<Mutex<VecDeque<At>>>,
    /// What a request gets while the service is stopped: nothing, or a proxy's own answer.
    while_stopped: Arc<Mutex<Option<At>>>,
    /// The path and the body of each request that arrived.
    arrived: Arc<Mutex<Vec<(String, String)>>>,
    /// The nonce that each of them was signed with.
    nonces: Arc<Mutex<Vec<String>>>,
    /// Told of each arrival.
    arrival: Mutex<mpsc::Receiver<String>>,
}

impl Gate {
    fn start() -> Gate {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, arrival) = mpsc::channel();
        let gate = Gate {
            url: format!("http://{address}"),
            address,
            service: Arc::default(),
            next: Arc::default(),
            while_stopped: Arc::default(),
            arrived: Arc::default(),
            nonces: Arc::default(),
            arrival: Mutex::new(arrival),
        };
        let (service, next, while_stopped, arrived, nonces) =
            (gate.service.clone(), gate.next.clone(), gate.while_stopped.clone(), gate.arrived.clone(), gate.nonces.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let (service, next, while_stopped, arrived, nonces, sender) =
                    (service.clone(), next.clone(), while_stopped.clone(), arrived.clone(), nonces.clone(), sender.clone());
                std::thread::spawn(move || {
                    let Some((path, head, body)) = read_request(&stream) else { return };
                    let service = *service.lock().unwrap();
                    let at = next.lock().unwrap().pop_front().unwrap_or(match service {
                        Some(_) => At::Pass,
                        None => while_stopped.lock().unwrap().clone().unwrap_or(At::LoseRequest),
                    });
                    arrived.lock().unwrap().push((path.clone(), body.clone()));
                    nonces.lock().unwrap().extend(head.lines().filter_map(|line| Some(line.strip_prefix("kynes-nonce: ")?.to_owned())));
                    let _ = sender.send(path);
                    let answer = match &at {
                        At::Pass | At::LoseAnswer | At::HoldAnswer => forward(service, &head, &body),
                        At::Answer(status, body) => Some(format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{body}", body.len())),
                        At::LoseRequest | At::HoldRequest => None,
                    };
                    if matches!(at, At::HoldAnswer | At::HoldRequest) {
                        // Until the command goes away.
                        let _ = (&stream).read(&mut [0]);
                    } else if let (At::Pass | At::Answer(..), Some(answer)) = (at, answer) {
                        let _ = (&stream).write_all(answer.as_bytes());
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
        });
        gate
    }

    /// Says what happens to the next requests, and forgets the arrivals so far.
    fn then(&self, next: impl IntoIterator<Item = At>) {
        while self.arrival.lock().unwrap().try_recv().is_ok() {}
        self.next.lock().unwrap().extend(next);
    }

    /// Waits until a request to a path that ends so has arrived, since the last one that was waited for.
    fn await_arrival(&self, path_ends: &str) {
        let arrival = self.arrival.lock().unwrap();
        while !arrival.recv_timeout(Duration::from_secs(20)).expect("a request arrives").ends_with(path_ends) {}
    }

    fn nonces(&self) -> Vec<String> {
        self.nonces.lock().unwrap().clone()
    }

    /// The body of each submission that arrived.
    fn submissions(&self) -> Vec<String> {
        self.arrived.lock().unwrap().iter().filter(|(path, _)| path == "/api/agent/requests").map(|(_, body)| body.clone()).collect()
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.address);
    }
}

/// The path, the head and the body of a request.
fn read_request(stream: &TcpStream) -> Option<(String, String, String)> {
    let mut reader = BufReader::new(stream);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let path = head.split_whitespace().nth(1)?.to_owned();
    Some((path, head, text(&body)))
}

/// Sends a request on to the service and returns its whole answer, or `None` when it stops first.
fn forward(service: Option<SocketAddr>, head: &str, body: &str) -> Option<String> {
    let mut upstream = TcpStream::connect(service?).ok()?;
    upstream.write_all(format!("{head}connection: close\r\n\r\n{body}").as_bytes()).ok()?;
    let mut answer = String::new();
    upstream.read_to_string(&mut answer).ok()?;
    (!answer.is_empty()).then_some(answer)
}

// The agent.

/// A machine that an agent runs `kynes` on, as the thread [`LEAD`].
struct Agent {
    home: TempDir,
    env: BTreeMap<String, String>,
    /// Every pickup secret that was in the state directory, also of requests whose directory is gone.
    secrets: Mutex<BTreeSet<String>>,
    /// The secret of every voucher that it was handed.
    vouchers: Mutex<BTreeSet<String>>,
}

/// What a command printed and how it ended.
#[derive(Debug)]
struct Ended {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Ended {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|error| panic!("{error}: {self:?}"))
    }
}

impl From<Output> for Ended {
    fn from(output: Output) -> Ended {
        Ended { code: output.status.code(), stdout: text(&output.stdout), stderr: text(&output.stderr) }
    }
}

impl Agent {
    fn new(service: &str) -> Agent {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/kynes");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(home.path().join("key"), KEY.file()).unwrap();
        let env = BTreeMap::from([("T3CODE_THREAD_ID".to_owned(), LEAD.to_owned())]);
        let agent = Agent { home, env, secrets: Mutex::default(), vouchers: Mutex::default() };
        agent.configure(&format!("service-url: {service}\nssh-identity: file:~/key\n"));
        agent
    }

    /// Writes the user's `client.yml`.
    fn configure(&self, text: &str) {
        std::fs::write(self.home.path().join(".config/kynes/client.yml"), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command
            .args(args)
            .env_clear()
            .env("HOME", self.home.path())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(&self.env)
            .current_dir(self.home.path())
            .stdin(Stdio::null());
        command
    }

    /// Runs `kynes` to its end. It never prints a pickup secret, a private key, a voucher or a token.
    #[track_caller]
    fn run(&self, args: &[&str], code: i32) -> Ended {
        self.note_secrets();
        self.check(self.command(args).output().unwrap().into(), code)
    }

    #[track_caller]
    fn check(&self, ended: Ended, code: i32) -> Ended {
        assert_eq!(ended.code, Some(code), "stdout:\n{}\nstderr:\n{}", ended.stdout, ended.stderr);
        let printed = format!("{}{}", ended.stdout, ended.stderr);
        assert!(!printed.contains(&*PRIVATE) && !printed.contains("kynes.alice."), "{printed}");
        self.note_secrets();
        for secret in self.secrets.lock().unwrap().iter().chain(self.vouchers.lock().unwrap().iter()) {
            assert!(!printed.contains(secret), "{printed}");
        }
        ended
    }

    /// Notes the pickup secret of each request before a command may remove it.
    fn note_secrets(&self) {
        let secrets = self.kept().into_iter().filter_map(|id| std::fs::read_to_string(self.dir(&id).join("pickup-secret")).ok());
        self.secrets.lock().unwrap().extend(secrets);
    }

    /// Starts `kynes`, and returns once it has printed the id of its request.
    fn start(&self, args: &[&str]) -> Started {
        let mut child = self.command(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        stderr.read_line(&mut line).unwrap();
        let id = line.strip_prefix("Request ").and_then(|rest| rest.split_once(':')).unwrap_or_else(|| panic!("{line}")).0.to_owned();
        self.note_secrets();
        Started { id, child, stderr, printed: line }
    }

    fn requests_dir(&self) -> PathBuf {
        self.home.path().join(".local/state/kynes/requests")
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.requests_dir().join(id)
    }

    /// The ids of the requests whose directory is there.
    fn kept(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.requests_dir()).into_iter().flatten();
        entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
    }

    fn file(&self, id: &str, name: &str) -> String {
        std::fs::read_to_string(self.dir(id).join(name)).unwrap()
    }

    /// The names of the files in the directory of a request.
    fn files(&self, id: &str) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(self.dir(id)).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

/// A command that is running.
struct Started {
    id: String,
    child: Child,
    stderr: BufReader<std::process::ChildStderr>,
    printed: String,
}

impl Started {
    /// Waits for a line on standard error that holds `wanted`.
    fn await_line(&mut self, wanted: &str) {
        loop {
            let mut line = String::new();
            assert!(self.stderr.read_line(&mut line).unwrap() > 0, "{wanted:?} was not printed: {}", self.printed);
            self.printed.push_str(&line);
            if line.contains(wanted) {
                return;
            }
        }
    }

    fn wait(mut self) -> Ended {
        self.stderr.read_to_string(&mut self.printed).unwrap();
        let output = self.child.wait_with_output().unwrap();
        Ended { code: output.status.code(), stdout: text(&output.stdout), stderr: self.printed }
    }

    /// Kills it, as a stopped machine or an impatient caller does, and returns the id it had printed.
    fn kill(mut self) -> String {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        self.id
    }
}

/// A request for the grant `merge` for a day.
const REQUEST: &[&str] = &["request", "--label", "Kynes release night", "--grant", "merge=wyrd-company/kynes", "--ttl", "24h"];

/// What is in the directory while the service has not said that the request is stored, and afterwards.
const UNSENT: &[&str] = &["pickup-secret", "service-url", "submission.json"];
const SENT: &[&str] = &["pickup-secret", "receipt.json", "service-url"];
const COLLECTED: &[&str] = &["pickup-secret", "receipt.json", "service-url", "token"];

fn with<'a>(args: &[&'a str], more: &[&'a str]) -> Vec<&'a str> {
    [args, more].concat()
}

/// Submits a request and returns its id.
fn submit(agent: &Agent) -> String {
    agent.run(&with(REQUEST, &["--json"]), 0).json()["id"].as_str().unwrap().to_owned()
}

// The token reaches the thread that asked.

#[test]
fn a_waiting_request_ends_with_a_token_that_verifies_and_that_collect_returns_again() {
    let world = World::new();
    let agent = world.agent();
    let mut waiting = agent.start(&with(REQUEST, &["--wait"]));
    waiting.await_line(&format!("An operator reviews it at {}/requests/{}", world.gate.url, waiting.id));
    // Undecided, and held open: the first pickup asks, the second waits.
    world.gate.await_arrival("/pickup");
    world.gate.await_arrival("/pickup");
    let id = waiting.id.clone();
    assert_eq!(world.approve(&id).0, 201);
    let ended = agent.check(waiting.wait(), 0);
    let path = agent.dir(&id).join("token");
    let printed = format!(
        "Token collected.\nId:         {id}\nStatus:     approved\nReview URL: {}/requests/{id}\nToken file: {}\n",
        world.gate.url,
        path.display()
    );
    assert_eq!(ended.stdout, printed);

    let verified = agent.run(&["verify", "--token-file", path.to_str().unwrap(), "--grant", "merge=wyrd-company/kynes"], 0);
    assert!(verified.stdout.starts_with("VALID: this token carries operator alice's authority"), "{}", verified.stdout);
    let times = agent.run(&["verify", "--token-file", path.to_str().unwrap(), "--json"], 0).json();
    let time = |field: &str| OffsetDateTime::parse(times[field].as_str().unwrap(), &Rfc3339).unwrap();
    assert_eq!(time("expires") - time("issued"), time::Duration::hours(24), "--ttl counts from the signing");

    // Only its owner reads what is kept, and the submission is not kept.
    assert_eq!(agent.files(&id), COLLECTED);
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    for dir in [agent.home.path().join(".local/state/kynes"), agent.requests_dir(), agent.dir(&id)] {
        assert_eq!(mode(&dir), 0o700, "{}", dir.display());
    }
    for name in COLLECTED {
        assert_eq!(mode(&agent.dir(&id).join(name)), 0o600, "{name}");
    }

    // The same token again after its file is deleted or damaged, for as long as it is live.
    let token = agent.file(&id, "token");
    std::fs::remove_file(&path).unwrap();
    let collected = agent.run(&["collect", &id], 0);
    assert_eq!(collected.stdout, format!("Token collected.\nId:         {id}\nStatus:     approved\nToken file: {}\n", path.display()));
    assert_eq!(agent.file(&id, "token"), token);
    std::fs::write(&path, "damaged").unwrap();
    let collected = agent.run(&["collect", &id, "--wait", "--json"], 0);
    assert_eq!(collected.json(), json!({ "id": id, "status": "approved", "token-file": path }));
    assert_eq!(agent.file(&id, "token"), token);
    assert_eq!((world.requests().len(), world.tokens(), world.keys.signed.load(Ordering::SeqCst)), (1, 1, 1));

    // Once it is revoked it is gone, and so is its directory.
    let (_, tokens) = world.operate(Method::GET, "/api/tokens", None);
    let revoke = format!("/api/tokens/{}/revoke", tokens["tokens"][0]["id"].as_str().unwrap());
    assert_eq!(world.operate(Method::POST, &revoke, None).0, 200);
    let revoked = agent.run(&["collect", &id, "--json"], 1);
    assert_eq!(revoked.json(), json!({ "id": id, "status": "revoked" }));
    assert!(revoked.stderr.contains("the operator revoked the token"), "{}", revoked.stderr);
    assert!(!agent.dir(&id).exists());
    let gone = agent.run(&["collect", &id], 2);
    assert!(gone.stderr.contains(&format!("there is no request {id}")), "{}", gone.stderr);
}

#[test]
fn a_token_requested_for_another_thread_verifies_for_that_thread_and_not_for_the_one_that_asked() {
    let world = World::new();
    let agent = world.agent();
    let submitted = agent.run(&with(REQUEST, &["--as", "t3-thread:helper", "--json"]), 0).json();
    let id = submitted["id"].as_str().unwrap();
    assert_eq!(world.approve(id).0, 201);
    let collected = agent.run(&["collect", id, "--json"], 0).json();
    let path = collected["token-file"].as_str().unwrap();
    let refused = agent.run(&["verify", "--token-file", path], 1);
    assert!(refused.stdout.starts_with("INVALID (not-holder)"), "{}", refused.stdout);
    let mut helper = world.agent();
    helper.env.insert("T3CODE_THREAD_ID".to_owned(), "helper".to_owned());
    helper.run(&["verify", "--token-file", path], 0);
}

#[test]
fn collect_says_that_a_request_is_not_decided_and_that_it_ended_without_a_token() {
    let world = World::new();
    let agent = world.agent();
    let (id, denied) = (submit(&agent), submit(&agent));
    let undecided = agent.run(&["collect", &id, "--json"], 5);
    assert_eq!(undecided.json(), json!({ "id": id, "status": "pending" }));
    // Whoever collects may be the first to have the review URL to pass on, so it is there each time.
    let review = format!("The request {id} is stored and not decided yet. An operator reviews it at {}/requests/{id}\n", world.gate.url);
    assert!(undecided.stderr.contains(&review), "{}", undecided.stderr);
    for args in [&["collect", &id][..], &["collect", &id, "--wait", "--timeout", "1s"]] {
        let undecided = agent.run(args, 5);
        assert_eq!((undecided.stdout.as_str(), undecided.stderr.matches(&review).count()), ("", 1), "{}", undecided.stderr);
    }
    assert_eq!(agent.files(&id), SENT);

    world.deny(&denied);
    let ended = agent.run(&["collect", &denied, "--json"], 1);
    assert_eq!(ended.json(), json!({ "id": denied, "status": "denied" }));
    assert!(ended.stderr.contains("an operator denied the request"), "{}", ended.stderr);
    assert_eq!(agent.kept(), std::slice::from_ref(&id), "the denied one's directory is removed, and no other");

    // A command that waits hears of it too.
    let mut waiting = agent.start(&with(REQUEST, &["--wait", "--json"]));
    waiting.await_line("An operator reviews it at");
    let denied = waiting.id.clone();
    world.deny(&denied);
    let ended = agent.check(waiting.wait(), 1);
    assert_eq!((&ended.json()["id"], &ended.json()["status"]), (&json!(denied), &json!("denied")));
    assert!(ended.json()["review-url"].as_str().unwrap().ends_with(&denied), "{}", ended.stdout);
    assert_eq!(agent.kept(), std::slice::from_ref(&id));
}

#[test]
fn a_token_that_expired_or_was_revoked_ends_every_command_and_removes_what_was_collected() {
    std::thread::scope(|scope| {
        for (status, says) in [("expired", "the token has expired"), ("revoked", "the operator revoked the token")] {
            scope.spawn(move || {
                let world = World::new();
                let agent = world.agent();
                let end_tokens = || {
                    if status == "expired" {
                        return world.expire_tokens();
                    }
                    let (_, listed) = world.operate(Method::GET, "/api/tokens", None);
                    for token in listed["tokens"].as_array().unwrap() {
                        let revoke = format!("/api/tokens/{}/revoke", token["id"].as_str().unwrap());
                        assert_eq!(world.operate(Method::POST, &revoke, None).0, 200);
                    }
                };
                // One that was collected before, once and waiting.
                for args in [&["--json"][..], &["--wait", "--json"]] {
                    let id = submit(&agent);
                    assert_eq!(world.approve(&id).0, 201);
                    agent.run(&["collect", &id], 0);
                    assert_eq!(agent.files(&id), COLLECTED);
                    end_tokens();
                    let ended = agent.run(&with(&["collect", &id], args), 1);
                    assert_eq!(ended.json(), json!({ "id": id, "status": status }));
                    assert!(ended.stderr.contains(says), "{}", ended.stderr);
                    assert!(!agent.dir(&id).exists(), "the token's file goes too");
                }
                // One that ended before the command that waits for it could collect it.
                world.gate.then([At::Pass, At::LoseRequest]);
                let waiting = agent.start(&with(REQUEST, &["--wait", "--json"]));
                world.gate.await_arrival("/pickup");
                let id = waiting.id.clone();
                assert_eq!(world.approve(&id).0, 201);
                end_tokens();
                let ended = agent.check(waiting.wait(), 1);
                assert_eq!((&ended.json()["id"], &ended.json()["status"]), (&json!(id), &json!(status)));
                assert!(agent.kept().is_empty());
            });
        }
    });
}

#[test]
fn a_command_that_waits_has_the_service_hold_its_request_for_longer_than_others_may_take() {
    let world = World::new();
    let agent = world.agent();
    let waiting = agent.start(&with(REQUEST, &["--wait", "--json"]));
    world.gate.await_arrival("/pickup");
    world.gate.await_arrival("/pickup");
    // Any other request is given ten seconds.
    std::thread::sleep(Duration::from_millis(11_500));
    let waits = || -> Vec<Value> {
        let arrived = world.gate.arrived.lock().unwrap();
        let pickups = arrived.iter().filter(|(path, _)| path.ends_with("/pickup"));
        pickups.map(|(_, body)| serde_json::from_str::<Value>(body).unwrap()["wait-seconds"].clone()).collect()
    };
    assert_eq!(waits(), [0, 30], "it asks once, and then has one request held");
    let id = waiting.id.clone();
    assert_eq!(world.approve(&id).0, 201);
    let ended = agent.check(waiting.wait(), 0).json();
    assert_eq!(waits(), [0, 30]);
    // Everything a request command prints when it waits.
    let (_, entry) = world.operate(Method::GET, &format!("/api/requests/{id}"), None);
    let expected = json!({
        "id": id,
        "status": "approved",
        "created-at": entry["created-at"],
        "review-url": format!("{}/requests/{id}", world.gate.url),
        "token-file": agent.dir(&id).join("token"),
    });
    assert_eq!(ended, expected);
}

// Sending again.

#[test]
fn a_submission_whose_request_or_answer_is_lost_is_sent_again_and_stored_once() {
    // A proxy that answers for a service it cannot reach says nothing about the request either.
    let by_a_proxy = [
        (502, "<html>Bad gateway</html>"),
        (404, "404 page not found"),
        (404, r#"{"message":"no Route matched with those values"}"#),
        // In the form of Kynes's errors, with a code it does not have, or not here.
        (403, r#"{"code":"forbidden","message":"The gateway does not allow this."}"#),
        (404, r#"{"code":"not-found","message":"There is no such host."}"#),
        (422, r#"{"code":"not-json","message":"The gateway takes no JSON."}"#),
        (200, "<html>Back soon</html>"),
        (307, ""),
    ];
    let losses = [At::LoseRequest, At::LoseAnswer].into_iter().chain(by_a_proxy.map(|(status, body)| At::Answer(status, body.to_owned())));
    std::thread::scope(|scope| {
        for loss in losses {
            scope.spawn(move || {
                let world = World::new();
                let agent = world.agent();
                world.gate.then([loss.clone()]);
                let ended = agent.run(&with(REQUEST, &["--json"]), 0);
                let submissions = world.gate.submissions();
                assert_eq!(submissions.len(), 2, "{loss:?}");
                assert_eq!(submissions[0], submissions[1], "{loss:?}: the same body, byte for byte");
                // Each attempt has a proof of its own, or the second would be refused as a replay.
                let nonces: BTreeSet<String> = world.gate.nonces().into_iter().collect();
                assert_eq!(nonces.len(), 2, "{loss:?}: {nonces:?}");
                assert_eq!(ended.json()["status"], "pending", "{loss:?}");
                let id = ended.json()["id"].as_str().unwrap().to_owned();
                assert_eq!(agent.files(&id), SENT, "{loss:?}");
                assert_eq!((world.requests().into_keys().collect::<Vec<_>>(), agent.kept()), (vec![id.clone()], vec![id]), "{loss:?}");
            });
        }
    });
}

#[test]
fn a_command_killed_after_the_service_stored_the_request_is_resumed_from_the_id_it_had_printed() {
    let world = World::new();
    let agent = world.agent();
    world.gate.then([At::HoldAnswer]);
    let running = agent.start(REQUEST);
    world.gate.await_arrival("/requests");
    let deadline = Instant::now() + Duration::from_secs(10);
    while world.requests().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let id = running.kill();
    assert_eq!(agent.files(&id), UNSENT);
    assert!(!agent.file(&id, "submission.json").contains(&agent.file(&id, "pickup-secret")), "only its hash is sent");

    // The caller has never seen the review URL, so the command that resumes prints it.
    let resumed = agent.run(&["collect", &id], 5);
    assert!(resumed.stderr.contains(&format!("An operator reviews it at {}/requests/{id}", world.gate.url)), "{}", resumed.stderr);
    assert_eq!(agent.files(&id), SENT);
    assert_eq!(world.gate.submissions().len(), 2);
    assert_eq!(world.requests(), BTreeMap::from([(id.clone(), "pending".to_owned())]));
    assert_eq!(world.approve(&id).0, 201);
    agent.run(&["collect", &id], 0);
    assert_eq!(world.gate.submissions().len(), 2, "it is not sent again once it is known to be stored");

    // One that was killed while it waited for the decision is collected as if it had not been.
    let mut waiting = agent.start(&with(REQUEST, &["--wait"]));
    waiting.await_line("An operator reviews it at");
    let id = waiting.kill();
    assert_eq!(agent.files(&id), SENT);
    assert_eq!(world.approve(&id).0, 201);
    agent.run(&["collect", &id], 0);

    // One that was killed before its request arrived anywhere is stored by the command that resumes.
    world.gate.then([At::HoldRequest]);
    let running = agent.start(REQUEST);
    world.gate.await_arrival("/requests");
    let id = running.kill();
    assert_eq!(world.requests().len(), 2);
    agent.run(&["collect", &id], 5);
    assert_eq!(world.requests()[&id], "pending");
}

/// The command is stopped after it has deleted the submission and before anyone has read its result.
#[test]
fn a_command_stopped_before_its_result_is_read_leaves_the_review_url_to_the_command_that_resumes() {
    let world = World::new();
    let agent = world.agent();
    let (reader, writer) = full_pipe();
    let mut child = agent.command(REQUEST).stdout(writer).stderr(Stdio::null()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let id = loop {
        if let Some(id) =
            agent.kept().pop().filter(|id| agent.dir(id).join("receipt.json").exists() && !agent.dir(id).join("submission.json").exists())
        {
            break id;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    std::thread::sleep(Duration::from_millis(100));
    assert!(child.try_wait().unwrap().is_none(), "it cannot print its result");
    child.kill().unwrap();
    child.wait().unwrap();
    drop(reader);
    assert_eq!(agent.files(&id), SENT);
    let resumed = agent.run(&["collect", &id, "--json"], 5);
    assert_eq!(resumed.json(), json!({ "id": id, "status": "pending" }));
    assert!(resumed.stderr.contains(&format!("An operator reviews it at {}/requests/{id}\n", world.gate.url)), "{}", resumed.stderr);
    assert_eq!(world.gate.submissions().len(), 1, "the submission is not sent again for it");

    // Stopped between the two, it leaves both, and the submission is sent again and stored once.
    std::fs::write(agent.dir(&id).join("submission.json"), &world.gate.submissions()[0]).unwrap();
    let resumed = agent.run(&["collect", &id], 5);
    assert!(resumed.stderr.contains("An operator reviews it at"), "{}", resumed.stderr);
    assert_eq!((agent.files(&id), world.gate.submissions().len(), world.requests().len()), (names(SENT), 2, 1));
}

/// A pipe that is full and that nobody reads, so that whoever writes to it waits.
fn full_pipe() -> (std::io::PipeReader, std::io::PipeWriter) {
    let (reader, writer) = std::io::pipe().unwrap();
    let mut filler = writer.try_clone().unwrap();
    std::thread::spawn(move || while filler.write_all(&[b'x'; 1024]).is_ok() {});
    std::thread::sleep(Duration::from_millis(300));
    (reader, writer)
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn a_command_stopped_before_it_has_said_why_there_is_no_token_says_it_the_next_time() {
    let world = World::new();
    let agent = world.agent();
    let id = submit(&agent);
    world.deny(&id);
    let (reader, writer) = full_pipe();
    let mut child = agent.command(&["collect", &id, "--json"]).stdout(writer).stderr(Stdio::null()).spawn().unwrap();
    world.gate.await_arrival("/pickup");
    std::thread::sleep(Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "it cannot say what it has learned");
    child.kill().unwrap();
    child.wait().unwrap();
    drop(reader);
    assert_eq!(agent.files(&id), SENT);
    assert_eq!(agent.run(&["collect", &id, "--json"], 1).json(), json!({ "id": id, "status": "denied" }));
    assert!(agent.kept().is_empty());
}

#[test]
fn a_request_decided_between_two_attempts_ends_as_it_was_decided() {
    let world = World::new();
    let agent = world.agent();
    // Decides the request while the command thinks that nobody answered.
    let decided = |args: &[&str], decide: &dyn Fn(&str)| {
        world.gate.then([At::LoseAnswer]);
        let running = agent.start(&with(REQUEST, args));
        world.gate.await_arrival("/requests");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !world.requests().contains_key(&running.id) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        decide(&running.id);
        (running.id.clone(), running.wait())
    };
    let approve = |id: &str| assert_eq!(world.approve(id).0, 201);
    let deny = |id: &str| world.deny(id);

    let (id, ended) = decided(&["--json"], &approve);
    assert_eq!(agent.check(ended, 0).json()["status"], "approved");
    assert_eq!(agent.files(&id), SENT, "a command that does not wait does not collect");
    agent.run(&["collect", &id], 0);
    let (id, ended) = decided(&["--wait", "--json"], &approve);
    assert_eq!(agent.check(ended, 0).json()["token-file"], json!(agent.dir(&id).join("token")));
    for args in [&["--json"][..], &["--wait", "--json"]] {
        let (id, ended) = decided(args, &deny);
        let ended = agent.check(ended, 1);
        assert_eq!(ended.json()["status"], "denied");
        assert!(!agent.dir(&id).exists());
    }
}

#[test]
fn a_refused_identity_keeps_a_request_that_an_earlier_attempt_may_have_stored() {
    let world = World::new();
    let agent = world.agent();
    let refused = || At::Answer(401, r#"{"code":"client-unauthorized","message":"No."}"#.to_owned());
    // While it is sent again.
    world.gate.then([At::LoseAnswer, refused()]);
    let ended = agent.run(&with(REQUEST, &["--wait"]), 2);
    let id = agent.kept().pop().unwrap();
    assert!(ended.stderr.contains(&format!("refused the SSH identity with the fingerprint {}", KEY.fingerprint())), "{}", ended.stderr);
    assert!(ended.stderr.contains(&format!("`kynes collect {id} --wait` goes on from here.")), "{}", ended.stderr);
    assert_eq!(agent.files(&id), UNSENT);
    assert_eq!(world.requests()[&id], "pending", "it was stored by the first attempt");

    // Still refused, when it is resumed and when it is collected.
    world.gate.then([refused()]);
    agent.run(&["collect", &id], 2);
    assert_eq!(agent.files(&id), UNSENT);
    world.gate.then([At::Pass, refused()]);
    agent.run(&["collect", &id], 2);
    assert_eq!(agent.files(&id), SENT);
    // With a key that the service itself refuses, and with one that is gone.
    std::fs::write(agent.home.path().join("other"), Identity::plain(9).file()).unwrap();
    for identity in ["file:~/other", "file:~/gone"] {
        agent.run(&["collect", &id, "--ssh-identity", identity], 2);
        assert_eq!(agent.files(&id), SENT);
    }

    // Once it is right it goes on, and nothing was lost or stored twice.
    assert_eq!(world.approve(&id).0, 201);
    agent.run(&["collect", &id], 0);
    assert_eq!(world.requests().len(), 1);
}

#[test]
fn a_refused_request_leaves_nothing_behind() {
    let world = World::new();
    let agent = world.agent();
    // More directives than the service takes, which it alone knows.
    let too_many: Vec<&str> = [&["request", "--label", "x"][..], &["--directive", "x"].repeat(101)].concat();
    let ended = agent.run(&with(&too_many, &["--wait", "--json"]), 1);
    assert!(ended.stderr.contains("token request rejected (directives)"), "{}", ended.stderr);
    assert_eq!(ended.stdout, "");
    assert!(agent.kept().is_empty() && world.requests().is_empty());
    // When it is resumed too.
    world.gate.then([At::HoldRequest]);
    let running = agent.start(&too_many);
    world.gate.await_arrival("/requests");
    let id = running.kill();
    agent.run(&["collect", &id], 1);
    assert!(agent.kept().is_empty() && world.requests().is_empty());
}

// The time given with --timeout, and a service that does not answer.

#[test]
fn a_timeout_ends_with_5_when_the_last_attempt_that_completed_was_answered_and_with_3_otherwise() {
    let unavailable = || At::Answer(503, r#"{"code":"storage-unavailable","message":"Not now."}"#.to_owned());
    let approved = |world: &World| {
        let agent = world.agent();
        let id = submit(&agent);
        assert_eq!(world.approve(&id).0, 201);
        (agent, id)
    };
    // What happens to the attempts, one after the other, how the command ends, what it says, and what is left.
    let submitting = [
        (vec![At::HoldRequest], 3, "before the service answered", UNSENT),
        (vec![unavailable(), At::HoldRequest], 3, "Not now.", UNSENT),
        (vec![At::LoseRequest, At::HoldRequest], 3, "could not reach the service", UNSENT),
        (vec![At::LoseAnswer, At::HoldAnswer], 3, "could not reach the service", UNSENT),
        (vec![At::Pass, At::HoldRequest], 5, "is not decided yet", SENT),
        (vec![At::Pass, At::Pass], 5, "is not decided yet", SENT),
        (vec![unavailable(), At::Pass, At::HoldRequest], 5, "is not decided yet", SENT),
        (vec![At::Pass, unavailable(), At::HoldRequest], 3, "Not now.", SENT),
        (vec![At::Pass, At::Pass, At::LoseRequest, At::HoldRequest], 3, "could not reach the service", SENT),
    ];
    std::thread::scope(|scope| {
        for (attempts, code, says, files) in &submitting {
            scope.spawn(move || {
                let world = World::new();
                let agent = world.agent();
                world.gate.then(attempts.clone());
                let started = Instant::now();
                let ended = agent.run(&with(REQUEST, &["--wait", "--timeout", "3s", "--json"]), *code);
                assert!((2.9..6.0).contains(&started.elapsed().as_secs_f32()), "{attempts:?}: {:?}", started.elapsed());
                assert!(ended.stderr.contains(says) && ended.stderr.contains("--timeout ended"), "{attempts:?}: {}", ended.stderr);
                let id = agent.kept().pop().unwrap();
                assert!(ended.stderr.contains(&format!("`kynes collect {id} --wait` goes on from here.")), "{}", ended.stderr);
                assert_eq!(agent.files(&id), *files, "{attempts:?}");
                match code {
                    5 => assert_eq!(ended.json()["status"], "pending", "{attempts:?}"),
                    _ => assert_eq!(ended.stdout, "", "{attempts:?}"),
                }
                // Whatever it was, the request is there once and can still be collected.
                agent.run(&["collect", &id], 5);
                assert_eq!(world.requests(), BTreeMap::from([(id.clone(), "pending".to_owned())]), "{attempts:?}");
            });
        }
        // `collect --wait` of an approved request that is cut off, and of one that a repeated submission says is approved.
        scope.spawn(|| {
            let world = World::new();
            let (agent, id) = approved(&world);
            for (attempts, says) in
                [(vec![At::HoldAnswer], "before the service answered"), (vec![unavailable(), At::HoldRequest], "Not now.")]
            {
                world.gate.then(attempts);
                let ended = agent.run(&["collect", &id, "--wait", "--timeout", "2s"], 3);
                assert!(ended.stderr.contains(says), "{}", ended.stderr);
                assert_eq!(agent.files(&id), SENT);
            }
            agent.run(&["collect", &id, "--wait", "--timeout", "10s"], 0);
        });
        scope.spawn(|| {
            let world = World::new();
            let agent = world.agent();
            world.gate.then([At::LoseAnswer, At::HoldRequest]);
            let running = agent.start(REQUEST);
            world.gate.await_arrival("/requests");
            world.gate.await_arrival("/requests");
            let id = running.kill();
            assert_eq!(world.approve(&id).0, 201);
            world.gate.then([At::Pass, At::HoldAnswer]);
            let ended = agent.run(&["collect", &id, "--wait", "--timeout", "2s", "--json"], 5);
            assert_eq!(ended.json(), json!({ "id": id, "status": "approved" }));
            assert!(ended.stderr.contains("is approved and not collected yet"), "{}", ended.stderr);
            assert_eq!(agent.files(&id), SENT);
            agent.run(&["collect", &id], 0);
        });
    });
}

#[test]
fn a_timeout_before_anything_is_sent_stores_nothing_and_says_to_run_the_command_again() {
    let world = World::new();
    let mut agent = world.agent();
    let id = submit(&agent);
    let sent = world.gate.submissions().len();
    // An SSH agent that takes the call and never answers.
    let socket = agent.home.path().join("agent");
    let _silent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    agent.env.insert("SSH_AUTH_SOCK".to_owned(), socket.to_str().unwrap().to_owned());
    agent.env.insert("KYNES_SSH_IDENTITY".to_owned(), "comment:kynes-client".to_owned());
    let ended = agent.run(&with(REQUEST, &["--wait", "--timeout", "1s"]), 3);
    assert!(ended.stderr.contains("nothing is stored: run the command again"), "{}", ended.stderr);
    assert!(!ended.stderr.contains("kynes collect"), "{}", ended.stderr);
    assert_eq!((agent.kept(), world.gate.submissions().len()), (vec![id.clone()], sent));
    // The request of `collect` exists, so it can be run again.
    let ended = agent.run(&["collect", &id, "--wait", "--timeout", "1s"], 3);
    assert!(ended.stderr.contains(&format!("`kynes collect {id} --wait` goes on from here.")), "{}", ended.stderr);
    assert_eq!(agent.files(&id), SENT);

    // It is given with --wait, and is a duration.
    for args in [
        &["--timeout", "1s"][..],
        &["--wait", "--timeout", "soon"],
        &["--wait", "--timeout", "0s"],
        &["--wait", "--timeout", "999999999999999d"],
    ] {
        agent.run(&with(REQUEST, args), 2);
        agent.run(&with(&["collect", &id], args), 2);
    }
    assert_eq!(agent.kept(), [id]);
}

#[test]
fn collect_without_wait_asks_once() {
    let world = World::new();
    let agent = world.agent();
    let id = submit(&agent);
    for loss in [
        At::LoseRequest,
        At::LoseAnswer,
        At::Answer(503, "{}".to_owned()),
        At::Answer(404, "404 page not found".to_owned()),
        At::Answer(307, String::new()),
    ] {
        let before = world.gate.arrived.lock().unwrap().len();
        world.gate.then([loss.clone()]);
        let ended = agent.run(&["collect", &id], 3);
        assert_eq!(world.gate.arrived.lock().unwrap().len(), before + 1, "{loss:?}");
        assert!(ended.stderr.contains(&format!("`kynes collect {id} --wait` goes on from here.")), "{}", ended.stderr);
        assert_eq!(agent.files(&id), SENT, "{loss:?}");
    }
    // The submission that is still saved is sent once too.
    world.gate.then([At::HoldRequest]);
    let running = agent.start(REQUEST);
    world.gate.await_arrival("/requests");
    let id = running.kill();
    world.gate.then([At::LoseAnswer]);
    agent.run(&["collect", &id], 3);
    assert_eq!(agent.files(&id), UNSENT);
    agent.run(&["collect", &id], 5);
    assert_eq!(world.requests()[&id], "pending");
}

// The service stops.

#[test]
fn a_command_that_waits_outlasts_a_restart_of_the_service() {
    let world = World::new();
    let agent = world.agent();
    let mut waiting = agent.start(&with(REQUEST, &["--wait"]));
    waiting.await_line("An operator reviews it at");
    let id = waiting.id.clone();
    world.gate.await_arrival("/pickup");
    world.gate.await_arrival("/pickup");
    // A proxy answers 404 for it meanwhile, as one that finds services by their containers does.
    *world.gate.while_stopped.lock().unwrap() = Some(At::Answer(404, "404 page not found".to_owned()));
    world.stop();
    world.gate.await_arrival("/pickup");
    world.gate.await_arrival("/pickup");
    assert_eq!(agent.files(&id), SENT);
    world.start();
    assert_eq!(world.approve(&id).0, 201);
    let ended = agent.check(waiting.wait(), 0);
    assert!(
        ended.stderr.contains("but not as Kynes does") && ended.stderr.contains("Trying again for up to 5 minutes"),
        "{}",
        ended.stderr
    );
}

/// The service stops at a step of an approval, while the agent waits. The agent ends as the request does, and the token is signed at most once.
#[test]
fn a_stop_at_each_step_of_signing_yields_one_token_or_none() {
    #[derive(Clone, Copy, Debug)]
    enum StopAt {
        /// Before the operator approves.
        Pending,
        Step(Step),
        /// The token was signed and could not be stored.
        NotStored,
        /// The token is stored, and the answer has not left.
        Stored,
    }
    std::thread::scope(|scope| {
        for at in [StopAt::Pending, StopAt::Step(Step::Signing), StopAt::Step(Step::Signed), StopAt::NotStored, StopAt::Stored] {
            scope.spawn(move || {
                let world = World::new();
                let agent = world.agent();
                let mut waiting = agent.start(&with(REQUEST, &["--wait", "--json"]));
                waiting.await_line("An operator reviews it at");
                let id = waiting.id.clone();
                match at {
                    StopAt::Pending => {}
                    StopAt::Step(step) => {
                        let reached = world.keys.stop_at(step);
                        std::thread::scope(|scope| {
                            let approving = scope.spawn(|| world.approve(&id).0);
                            reached.recv_timeout(Duration::from_secs(10)).unwrap();
                            assert_eq!(world.requests()[&id], "issuing", "{at:?}");
                            agent.run(&["collect", &id], 5);
                            world.stop();
                            assert_eq!(approving.join().unwrap(), 0, "{at:?}: the approval is not answered");
                        });
                    }
                    StopAt::NotStored => {
                        world.fail_storing(true);
                        let (status, body) = world.approve(&id);
                        assert_eq!((status, &body["code"]), (503, &json!("token-not-stored")));
                        world.fail_storing(false);
                    }
                    StopAt::Stored => assert_eq!(world.approve(&id).0, 201),
                }
                if !matches!(at, StopAt::Step(_)) {
                    world.stop();
                }
                world.start();
                let signed = world.keys.signed.load(Ordering::SeqCst);
                let ended = match at {
                    StopAt::Pending => {
                        assert_eq!(world.approve(&id).0, 201);
                        agent.check(waiting.wait(), 0)
                    }
                    StopAt::Stored => agent.check(waiting.wait(), 0),
                    StopAt::Step(_) | StopAt::NotStored => {
                        let ended = agent.check(waiting.wait(), 1);
                        assert!(ended.stderr.contains("the service stopped while it was signing the token"), "{at:?}: {}", ended.stderr);
                        // Its operator sees what became of it, and cannot approve it again.
                        let (_, entry) = world.operate(Method::GET, &format!("/api/requests/{id}"), None);
                        assert_eq!((&entry["status"], &entry["decided-by"]), (&json!("interrupted"), &json!("alice")), "{at:?}");
                        assert_eq!(world.approve(&id).0, 409, "{at:?}");
                        assert_eq!(world.keys.signed.load(Ordering::SeqCst), signed, "{at:?}: it is not signed again");
                        ended
                    }
                };
                let expected = if ended.code == Some(0) { ("approved", 1) } else { ("interrupted", 0) };
                assert_eq!((ended.json()["status"].as_str().unwrap(), world.tokens()), expected, "{at:?}");
                // The same submission sent again says the same, and creates and signs nothing.
                let (status, again) = world.submit_again();
                assert_eq!((status, &again["id"], &again["status"]), (200, &json!(id), &json!(expected.0)), "{at:?}");
                assert_eq!(world.tokens(), expected.1, "{at:?}");
                assert_eq!(world.requests(), BTreeMap::from([(id.clone(), expected.0.to_owned())]), "{at:?}");
                assert_eq!(agent.dir(&id).exists(), expected.1 == 1, "{at:?}");
                assert!(world.keys.signed.load(Ordering::SeqCst) <= 1, "{at:?}");
            });
        }
    });
}

/// The answer to the submission itself says that the request was interrupted, so the command has nothing to ask a pickup for.
#[test]
fn a_submission_answered_as_interrupted_ends_the_command_without_a_pickup() {
    std::thread::scope(|scope| {
        for resumed in [false, true] {
            for args in [&["--json"][..], &["--wait", "--json"]] {
                scope.spawn(move || {
                    let world = World::new();
                    let agent = world.agent();
                    world.gate.then([if resumed { At::HoldAnswer } else { At::LoseAnswer }]);
                    let running = agent.start(&with(REQUEST, args));
                    let id = running.id.clone();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !world.requests().contains_key(&id) {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let running = if resumed {
                        running.kill();
                        None
                    } else {
                        // The attempts that follow do not reach the service before it has been stopped and started.
                        *world.gate.service.lock().unwrap() = None;
                        Some(running)
                    };
                    let reached = world.keys.stop_at(Step::Signing);
                    std::thread::scope(|scope| {
                        scope.spawn(|| world.approve(&id));
                        reached.recv_timeout(Duration::from_secs(10)).unwrap();
                        world.stop();
                    });
                    world.start();
                    let ended = match running {
                        Some(running) => agent.check(running.wait(), 1),
                        None => agent.run(&with(&["collect", &id], args), 1),
                    };
                    assert_eq!((&ended.json()["id"], &ended.json()["status"]), (&json!(id), &json!("interrupted")));
                    assert!(ended.stderr.contains("the service stopped while it was signing the token"), "{}", ended.stderr);
                    assert!(agent.kept().is_empty(), "{args:?}");
                    let arrived = world.gate.arrived.lock().unwrap();
                    assert!(arrived.iter().all(|(path, _)| path == "/api/agent/requests"), "no pickup: {arrived:?}");
                });
            }
        }
    });
}

#[test]
fn a_request_the_service_cannot_store_yet_is_sent_again_until_it_can() {
    let world = World::new();
    let agent = world.agent();
    let database = rusqlite::Connection::open(world.state.path().join(FILE_NAME)).unwrap();
    let refuse = "CREATE TRIGGER fail_request BEFORE INSERT ON requests BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    database.execute_batch(refuse).unwrap();
    let running = agent.start(&with(REQUEST, &["--json"]));
    world.gate.await_arrival("/requests");
    world.gate.await_arrival("/requests");
    assert_eq!(agent.files(&running.id), UNSENT);
    assert!(world.requests().is_empty());
    database.execute_batch("DROP TRIGGER fail_request;").unwrap();
    let id = running.id.clone();
    assert_eq!(agent.check(running.wait(), 0).json()["status"], "pending");
    assert_eq!(world.requests(), BTreeMap::from([(id, "pending".to_owned())]));
}

#[test]
fn a_token_that_could_not_be_stored_reaches_the_agent_once_the_operator_finishes() {
    let world = World::new();
    let agent = world.agent();
    let mut waiting = agent.start(&with(REQUEST, &["--wait"]));
    waiting.await_line("An operator reviews it at");
    let id = waiting.id.clone();
    world.fail_storing(true);
    assert_eq!(world.approve(&id).0, 503);
    agent.run(&["collect", &id], 5);
    world.fail_storing(false);
    let (_, listed) = world.operate(Method::GET, "/api/requests", None);
    let entry = &listed["requests"][0];
    assert_eq!((&entry["id"], &entry["status"]), (&json!(id), &json!("issuing")));
    let (status, body) = world.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&entry["approved"]));
    assert_eq!(status, 201, "{body}");
    agent.check(waiting.wait(), 0);
    assert_eq!((world.tokens(), world.keys.signed.load(Ordering::SeqCst)), (1, 1));
}

#[test]
fn a_service_that_does_not_hold_the_request_ends_the_command_and_keeps_its_directory() {
    let mut world = World::new();
    let agent = world.agent();
    let id = submit(&agent);
    world.stop();
    let replaced = std::mem::replace(&mut world.state, tempfile::tempdir().unwrap());
    world.start();
    for args in [&["collect", &id][..], &["collect", &id, "--wait"]] {
        let ended = agent.run(args, 1);
        assert!(ended.stderr.contains("does not hand over the result") && ended.stderr.contains("is kept"), "{}", ended.stderr);
        assert_eq!(agent.files(&id), SENT);
    }
    // With its database back, nothing was lost.
    world.stop();
    world.state = replaced;
    world.start();
    assert_eq!(world.approve(&id).0, 201);
    agent.run(&["collect", &id], 0);
}

// What an endpoint can answer, and what the command makes of anything else.

/// Every way to spoil one field of an answer, and fields that belong to another one.
fn spoiled(good: &Value) -> Vec<Value> {
    // Every status that a request, a token or a voucher has anywhere.
    let statuses =
        ["pending", "issuing", "approved", "denied", "interrupted", "expired", "revoked", "cancelled", "live", "used-up", "Denied"];
    let mut answers = Vec::new();
    let mut with = |field: &str, value: Option<Value>| {
        let mut answer = good.clone();
        match value {
            Some(value) => answer[field] = value,
            None => drop(answer.as_object_mut().unwrap().remove(field)),
        }
        answers.push(answer);
    };
    for field in good.as_object().unwrap().keys() {
        with(field, None);
        for value in [Value::Null, json!(5), json!(""), json!("x"), json!([good[field]])] {
            with(field, Some(value));
        }
    }
    with("id", Some(json!("fedcba9876543210fedcba9876543210")));
    statuses.iter().for_each(|status| with("status", Some(json!(status))));
    // The start of a token, a token cut short, one with something around it, and one of nothing.
    let token = good["token"].as_str().unwrap_or("kynes.alice.x");
    let tokens =
        ["kynes.", "kynes..x", "kynes.alice.", "kynes.alice.AAAA", &token[..token.len() / 2], &format!("{token} "), &format!("\n{token}")];
    tokens.iter().for_each(|token| with("token", Some(json!(token))));
    answers.extend([json!([good]), json!({}), Value::Null, json!("x")]);
    answers
}

/// An answer with what a later service might add: a field, and one that holds more.
fn extended(answer: &Value) -> [Value; 2] {
    let with = |added: Value| {
        let mut answer = answer.clone();
        answer["a-later-field"] = added;
        answer
    };
    [with(json!("x")), with(json!({ "status": "revoked", "token": "", "more": [{ "code": 5 }] }))]
}

/// One table for every endpoint that the agent commands call: each answer that the OpenAPI definition gives it, spoiled in every way, under every status. What the definition does not allow is no answer, so the command exits 3 and leaves every file as it was. What it does allow is acted on. A field that it does not have for the endpoint changes nothing about either.
#[test]
fn an_answer_that_the_endpoint_does_not_give_changes_nothing() {
    let openapi = OpenApi::load();
    let (submission, pickup) = ("POST /api/agent/requests", "POST /api/agent/requests/{id}/pickup");
    let listing = "GET /api/agent/templates";
    let enrollment = ["POST /api/agent/enroll", "GET /api/agent/enroll"];
    // A new agent endpoint fails here until it has a row below.
    let all = BTreeSet::from([submission, pickup, listing, enrollment[0], enrollment[1]].map(str::to_owned));
    assert_eq!(openapi.agent_endpoints(), all);
    // Each command takes a moment, so they are shared out.
    const PARTS: usize = 4;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            check_template_list_answers(&openapi, listing);
            check_template_pickup_answers(&openapi, pickup);
            enroll::check_answers(&openapi, enrollment[0]);
        });
        // These wait most of the time.
        scope.spawn(|| enroll::check_answers(&openapi, enrollment[1]));
        for (endpoint, part) in [submission, pickup].into_iter().flat_map(|endpoint| (0..PARTS).map(move |part| (endpoint, part))) {
            let openapi = &openapi;
            scope.spawn(move || {
                let world = World::new();
                let agent = world.agent();
                // A submission that may have been lost, or a token that was collected.
                let (id, token) = if endpoint == submission {
                    world.gate.then([At::HoldRequest]);
                    let running = agent.start(REQUEST);
                    world.gate.await_arrival("/requests");
                    (running.kill(), String::new())
                } else {
                    let id = submit(&agent);
                    assert_eq!(world.approve(&id).0, 201);
                    agent.run(&["collect", &id], 0);
                    let token = agent.file(&id, "token").trim().to_owned();
                    (id, token)
                };
                let good: Vec<Value> = if endpoint == submission {
                    let receipt = |status: &str| {
                        json!({ "id": id, "status": status, "created-at": "2026-12-26T08:00:00Z", "review-url": format!("https://kynes.example.com/requests/{id}") })
                    };
                    ["denied", "pending", "approved", "interrupted"].map(receipt).to_vec()
                } else {
                    let ended = ["denied", "pending", "interrupted", "expired", "revoked"].map(|status| json!({ "status": status }));
                    [&[json!({ "status": "approved", "token": token })][..], &ended].concat()
                };
                let mut answers: Vec<(u16, Value)> = Vec::new();
                for answer in &good {
                    answers.extend([200, 201, 202, 204, 299].map(|status| (status, answer.clone())));
                    answers.extend(extended(answer).map(|answer| (200, answer)));
                    answers.extend(extended(answer).map(|answer| (202, answer)));
                }
                // The token of an approval, on an answer that has none.
                answers.extend(good.iter().map(|answer| {
                    let mut answer = answer.clone();
                    answer["token"] = json!(token);
                    (200, answer)
                }));
                // One of each shape: those that follow differ from the second in their status alone.
                for answer in &good[..2] {
                    answers.extend(spoiled(answer).into_iter().map(|answer| (200, answer)));
                }
                for status in [400, 403, 404, 405, 409, 415, 422, 429] {
                    let codes = [
                        "bad-request",
                        "not-found",
                        "pickup-hash-in-use",
                        "not-json",
                        "invalid-request",
                        "voucher-unknown",
                        "voucher-cancelled",
                        "voucher-used-up",
                        "voucher-expired",
                        "no-keypair",
                        "template-changed",
                        "template-name-in-use",
                        "x",
                    ];
                    answers.extend(codes.map(|code| (status, json!({ "code": code, "message": "No." }))));
                }
                let refusal = json!({ "code": "invalid-request", "message": "No." });
                answers.extend(spoiled(&refusal).into_iter().chain(extended(&refusal)).map(|error| (422, error)));

                let read = || -> BTreeMap<String, String> {
                    if !agent.dir(&id).exists() {
                        return BTreeMap::new();
                    }
                    agent.files(&id).into_iter().map(|name| (name.clone(), agent.file(&id, &name))).collect()
                };
                let before = read();
                // What the command does with an answer: how it ends, and what it leaves.
                let act = |status: u16, answer: &Value| {
                    let _ = std::fs::remove_dir_all(agent.dir(&id));
                    std::fs::create_dir_all(agent.dir(&id)).unwrap();
                    before.iter().for_each(|(name, text)| std::fs::write(agent.dir(&id).join(name), text).unwrap());
                    world.gate.then([At::Answer(status, answer.to_string())]);
                    let ended = Ended::from(agent.command(&["collect", &id, "--json"]).output().unwrap());
                    (ended.code, ended.stdout, ended.stderr, read())
                };
                let uri = endpoint.split_once(' ').unwrap().1.replace("{id}", &id);
                let mut seen = BTreeMap::from([(true, 0), (false, 0)]);
                for (status, answer) in answers.into_iter().skip(part).step_by(PARTS) {
                    // The fields that the definition has for the endpoint, written out here so that the table does not take them from the code.
                    let fields: &[&str] = match (endpoint, status) {
                        (_, 400..) => &["code", "message", "field"],
                        (endpoint, _) if endpoint == submission => &["id", "status", "created-at", "review-url"],
                        _ => &["status", "token", "template", "voucher"],
                    };
                    let mut known = answer.clone();
                    if let Value::Object(object) = &mut known {
                        object.retain(|name, _| fields.contains(&name.as_str()));
                    }
                    let defined = openapi.check("POST", &uri, None, status, Some("application/json"), known.to_string().as_bytes()).is_ok()
                        && known.get("id").is_none_or(|answered| *answered == json!(id))
                        && known.get("token").is_none_or(|answered| *answered == json!(token))
                        && !(endpoint == pickup && known["status"] == "approved" && known.get("token").is_none())
                        && (endpoint != pickup || (known.get("voucher").is_none() && known["status"] != "cancelled"));
                    let ended = act(status, &answer);
                    let what = format!("{endpoint} answered {status} {answer}: {ended:?}");
                    let (code, stdout, stderr, left) = &ended;
                    if !defined {
                        assert_eq!((*code, stdout.as_str()), (Some(3), ""), "{what}");
                        assert!(stderr.contains("but not as Kynes does"), "{what}");
                        assert_eq!(*left, before, "{what}");
                    } else if known == answer {
                        assert!(matches!(code, Some(0 | 1 | 5)), "{what}");
                    } else {
                        assert_eq!(ended, act(status, &known), "{what}: as without what was added");
                    }
                    *seen.get_mut(&defined).unwrap() += 1;
                }
                assert!(seen[&true] >= 2 && seen[&false] >= 30, "{endpoint}: {seen:?}");
            });
        }
    });
}

/// Both new pickup forms are compared against the endpoint definition and the request's saved kind.
fn check_template_pickup_answers(openapi: &OpenApi, endpoint: &str) {
    let world = World::new();
    let agent = world.agent();
    let token_request = submit(&agent);
    let (status, approval) = world.approve(&token_request);
    assert_eq!(status, 201);
    let token = json!({ "status": "approved", "token": approval["token"]["token"] });
    assert!(token["token"].as_str().is_some());
    // The same answer is usable for a token request; it is the saved kind that makes it wrong below.
    world.gate.then([At::Answer(200, token.to_string())]);
    agent.run(&["collect", &token_request], 0);
    std::fs::write(agent.home.path().join("draft.json"), r#"{"name":"draft","label":"Draft"}"#).unwrap();
    let id = agent.run(&["request-template", "--file", "draft.json", "--json"], 0).json()["id"].as_str().unwrap().to_owned();
    let uri = endpoint.split_once(' ').unwrap().1.replace("{id}", &id);
    let team = json!({
        "id": "0123456789abcdef0123456789abcdef", "name": "draft", "revision": 2, "label": "Edited",
        "operator-choice": null, "grants": [{ "name": "merge", "value": null, "delegable": false }], "directives": [],
        "lifetime-seconds": null, "limits": null,
    });
    let personal = json!({ "status": "approved" });
    let shared = json!({ "status": "approved", "template": team });
    let mut cases = vec![personal.clone(), shared.clone(), token, json!({ "status": "denied", "template": team })];
    cases.extend(spoiled(&shared));
    cases.extend(["interrupted", "expired", "revoked"].map(|status| json!({ "status": status })));
    let mut unknown = shared.clone();
    unknown["template"]["later-field"] = json!("ignored");
    cases.push(unknown);
    let mut bad_grant = shared.clone();
    bad_grant["template"]["grants"][0]["value"] = json!(17);
    cases.push(bad_grant);
    let mut mixed = shared.clone();
    mixed["token"] = json!("kynes.alice.AAAA");
    cases.push(mixed);
    let mut leaks = shared.clone();
    leaks["template"]["directives"] = json!([agent.file(&id, "pickup-secret")]);
    cases.push(leaks);

    let before: Vec<_> = agent.files(&id).into_iter().map(|name| (name.clone(), agent.file(&id, &name))).collect();
    for status in [200, 201] {
        for answer in &cases {
            let mut known = answer.clone();
            if let Some(fields) = known.as_object_mut() {
                fields.retain(|field, _| matches!(field.as_str(), "status" | "template" | "token"));
            }
            if let Some(template) = known.get_mut("template").and_then(Value::as_object_mut) {
                template.remove("later-field");
            }
            let defined = openapi.check("POST", &uri, None, status, Some("application/json"), known.to_string().as_bytes()).is_ok()
                && !answer.to_string().contains(&agent.file(&id, "pickup-secret"))
                && known.get("token").is_none()
                && !matches!(known["status"].as_str(), Some("interrupted" | "expired" | "revoked"));
            world.gate.then([At::Answer(status, answer.to_string())]);
            let ended = Ended::from(agent.command(&["collect", &id, "--json"]).output().unwrap());
            let expected = if defined { 0 } else { 3 };
            assert_eq!(ended.code, Some(expected), "HTTP {status} {answer}: {ended:?}");
            let ended = agent.check(ended, expected);
            if defined {
                assert_eq!(ended.json(), json!({ "id": id, "status": "approved", "template": known.get("template") }));
            } else {
                assert!(ended.stdout.is_empty(), "{ended:?}");
            }
            let files: Vec<_> = agent.files(&id).into_iter().map(|name| (name.clone(), agent.file(&id, &name))).collect();
            assert_eq!(files, before);
        }
    }
}

#[test]
fn an_interrupted_submission_receipt_is_no_answer_for_a_template() {
    let world = World::new();
    let agent = world.agent();
    std::fs::write(agent.home.path().join("draft.json"), r#"{"name":"draft","label":"Draft"}"#).unwrap();
    world.gate.then([At::HoldAnswer]);
    let running = agent.start(&["request-template", "--file", "draft.json"]);
    let id = running.id.clone();
    world.gate.await_arrival("/api/agent/requests");
    running.kill();
    let (status, mut receipt) = world.submit_again();
    assert!(matches!(status, 200 | 201), "{receipt}");
    assert_eq!(receipt["id"], id);
    receipt["status"] = json!("interrupted");
    let before = agent.file(&id, "submission.json");
    world.gate.then([At::Answer(200, receipt.to_string())]);
    let ended = agent.run(&["collect", &id, "--json"], 3);
    assert!(ended.stdout.is_empty());
    assert_eq!(agent.file(&id, "submission.json"), before);
    assert!(!agent.dir(&id).join("receipt.json").exists());
    assert_eq!(world.requests()[&id], "pending");
}

/// The listing row of the agent answer table. It has no request id; even when a request already exists, listing is read-only.
fn check_template_list_answers(openapi: &OpenApi, endpoint: &str) {
    let (method, uri) = endpoint.split_once(' ').unwrap();
    let world = World::new();
    let agent = world.agent();
    let id = submit(&agent);
    assert_eq!(world.approve(&id).0, 201);
    agent.run(&["collect", &id], 0);
    let state = || agent.files(&id).into_iter().map(|name| agent.file(&id, &name)).collect::<Vec<_>>();
    let before = state();
    let entry = json!({
        "id": "0123456789abcdef0123456789abcdef",
        "name": "release", "revision": 1, "label": "Release",
        "operator-choice": { "delegable": true },
        "grants": [{ "name": "merge", "value": null, "delegable": true }],
        "directives": ["Review CI"], "lifetime-seconds": 28_800,
        "limits": { "max-tokens": 5, "valid-for-seconds": null },
    });
    let mut later = entry.clone();
    later["later-field"] = json!({ "a-number": 5 });
    later["grants"][0]["later-field"] = json!(true);
    let mut answers = vec![(200, json!([]), json!([])), (200, json!([later]), json!([entry]))];
    answers.extend([200, 201, 202, 204, 299].map(|status| (status, json!([entry]), json!([entry]))));
    for field in entry.as_object().unwrap().keys() {
        let mut without = entry.clone();
        without.as_object_mut().unwrap().remove(field);
        answers.push((200, json!([without]), json!([without])));
        let mut wrong = entry.clone();
        wrong[field] = json!(false);
        answers.push((200, json!([wrong]), json!([wrong])));
    }
    let mut wrong_grant = entry.clone();
    wrong_grant["grants"][0]["value"] = json!(34);
    for body in [entry.clone(), Value::Null, json!([wrong_grant]), json!({ "templates": [entry] })] {
        answers.push((200, body.clone(), body));
    }
    for status in [400, 403, 404, 405, 409, 415, 422, 429] {
        let error = json!({ "code": "not-found", "message": "No." });
        answers.push((status, error.clone(), error));
    }
    for (status, answer, known) in answers {
        let defined = openapi.check(method, uri, None, status, Some("application/json"), known.to_string().as_bytes()).is_ok();
        world.gate.then([At::Answer(status, answer.to_string())]);
        let ended = agent.run(&["templates", "--json"], if defined { 0 } else { 3 });
        if defined {
            assert_eq!(ended.json(), known);
        } else {
            assert!(ended.stdout.is_empty(), "{endpoint} answered {status} {answer}");
            assert!(ended.stderr.contains("but not as Kynes does"), "{}", ended.stderr);
        }
        assert_eq!(agent.kept(), [id.as_str()]);
        assert_eq!(state(), before, "{endpoint} answered {status} {answer}");
    }
}

// The state directory, and what never leaves it.

#[test]
fn the_state_is_kept_where_the_environment_says_and_a_place_that_cannot_be_used_stops_the_command_before_it_sends() {
    let world = World::new();
    let mut agent = world.agent();
    let elsewhere = tempfile::tempdir().unwrap();
    let id = {
        agent.env.insert("XDG_STATE_HOME".to_owned(), elsewhere.path().join("state").to_str().unwrap().to_owned());
        submit(&agent)
    };
    let dir = elsewhere.path().join("state/kynes/requests").join(&id);
    assert!(dir.join("pickup-secret").is_file() && agent.kept().is_empty());
    agent.run(&["collect", &id], 5);
    // Unset, empty and relative ones are not used.
    for value in ["", "relative/state"] {
        agent.env.insert("XDG_STATE_HOME".to_owned(), value.to_owned());
        agent.run(&["collect", &id], 2);
        let id = submit(&agent);
        assert!(agent.kept().contains(&id), "{value:?}");
    }

    let sent = world.gate.submissions().len();
    let file = elsewhere.path().join("file");
    std::fs::write(&file, "").unwrap();
    agent.env.insert("XDG_STATE_HOME".to_owned(), file.to_str().unwrap().to_owned());
    let ended = agent.run(REQUEST, 2);
    assert!(ended.stderr.starts_with("error: the state directory") && ended.stderr.contains("cannot be used"), "{}", ended.stderr);
    assert_eq!(world.gate.submissions().len(), sent, "nothing was sent");

    // A directory with something missing, and a token file that cannot be written.
    agent.env.insert("XDG_STATE_HOME".to_owned(), elsewhere.path().join("state").to_str().unwrap().to_owned());
    assert_eq!(world.approve(&id).0, 201);
    std::fs::create_dir(dir.join("token")).unwrap();
    let ended = agent.run(&["collect", &id], 2);
    assert!(ended.stderr.contains("cannot be used"), "{}", ended.stderr);
    std::fs::remove_dir(dir.join("token")).unwrap();
    agent.run(&["collect", &id], 0);
    std::fs::remove_file(dir.join("service-url")).unwrap();
    let ended = agent.run(&["collect", &id], 2);
    assert!(ended.stderr.contains("service-url"), "{}", ended.stderr);
    assert!(dir.is_dir());
}

impl Agent {
    /// Runs `kynes` with no file allowed to grow beyond 1 KiB, as on a disk that fills up. The write fails, or with `kill` it ends the process there.
    fn run_on_a_full_disk(&self, args: &[&str], kill: bool) -> Ended {
        self.note_secrets();
        // Standard output and error are pipes, which the limit does not touch.
        let limit = format!("ulimit -c 0; {} ulimit -f 1; exec \"$0\" \"$@\"", if kill { "" } else { "trap '' XFSZ;" });
        let command = self.command(args);
        let mut shell = Command::new("bash");
        shell.args(["-c", &limit]).arg(command.get_program()).args(command.get_args()).current_dir(self.home.path());
        shell.env_clear().envs(command.get_envs().filter_map(|(name, value)| Some((name, value?)))).stdin(Stdio::null());
        shell.output().unwrap().into()
    }
}

/// A request that takes more than 1 KiB, as does its token.
fn long_request() -> Vec<&'static str> {
    static DIRECTIVE: LazyLock<String> = LazyLock::new(|| "Do not merge until CI is green. ".repeat(60));
    with(REQUEST, &["--directive", &DIRECTIVE])
}

#[test]
fn a_disk_that_fills_up_while_the_state_is_written_leaves_nothing_sent() {
    let world = World::new();
    let agent = world.agent();
    // Half of the submission is written: that goes, with the directory made for it.
    let ended = agent.check(agent.run_on_a_full_disk(&long_request(), false), 2);
    assert!(ended.stderr.starts_with("error: the state directory") && ended.stderr.contains("cannot be used"), "{}", ended.stderr);
    assert!(agent.kept().is_empty() && agent.requests_dir().is_dir(), "it was there and is gone");
    // Killed at the same place: it has printed no id, and what is left was never sent.
    let ended = agent.run_on_a_full_disk(&long_request(), true);
    assert_eq!((ended.code, ended.stderr.contains("Request ")), (None, false), "{ended:?}");
    let left = agent.kept().pop().unwrap();
    assert!(!agent.files(&left).iter().any(|name| UNSENT.contains(&name.as_str())), "{:?}", agent.files(&left));
    assert!(world.gate.arrived.lock().unwrap().is_empty() && world.requests().is_empty());
    agent.run(&["collect", &left], 2);
    assert!(world.gate.arrived.lock().unwrap().is_empty());
}

#[test]
fn a_token_that_cannot_be_written_whole_leaves_the_one_that_was_there() {
    let world = World::new();
    let agent = world.agent();
    let id = agent.run(&with(&long_request(), &["--json"]), 0).json()["id"].as_str().unwrap().to_owned();
    assert_eq!(world.approve(&id).0, 201);
    // The first time there is none, so there is still none.
    agent.check(agent.run_on_a_full_disk(&["collect", &id], false), 2);
    assert_eq!(agent.files(&id), SENT);
    agent.run(&["collect", &id], 0);
    let token = agent.file(&id, "token");
    assert!(token.len() > 1024, "{}", token.len());

    // Then the write fails half way, and then the command is killed there.
    let ended = agent.check(agent.run_on_a_full_disk(&["collect", &id], false), 2);
    assert!(ended.stderr.contains("cannot be used"), "{}", ended.stderr);
    assert_eq!((agent.files(&id), agent.file(&id, "token")), (names(COLLECTED), token.clone()));
    let killed = agent.run_on_a_full_disk(&["collect", &id], true);
    assert_eq!(killed.code, None, "{killed:?}");
    assert_eq!(agent.file(&id, "token"), token);
    agent.run(&["collect", &id], 0);
    assert_eq!(agent.file(&id, "token"), token);
}

#[test]
fn collect_calls_the_service_the_request_was_sent_to_whatever_is_configured_now() {
    let (world, other) = (World::new(), World::new());
    let mut agent = world.agent();
    let id = submit(&agent);
    assert_eq!(agent.file(&id, "service-url").trim_end_matches('/'), world.gate.url);
    agent.env.insert("KYNES_SERVICE_URL".to_owned(), other.gate.url.clone());
    agent.run(&["collect", &id], 5);
    assert!(other.gate.arrived.lock().unwrap().is_empty());

    // Nor does any service have to be configured, as when `request` was given a flag.
    let bare = world.agent();
    bare.configure("ssh-identity: file:~/key\n");
    let submitted = bare.run(&with(REQUEST, &["--service-url", &world.gate.url, "--json"]), 0).json();
    bare.run(&["collect", submitted["id"].as_str().unwrap()], 5);

    // No key is looked for when nothing may be sent: in offline mode, or in the clear to another machine.
    let arrived = world.gate.arrived.lock().unwrap().len();
    agent.configure("offline: true\nssh-identity: file:~/gone\n");
    let ended = agent.run(&["collect", &id], 2);
    assert!(ended.stderr.contains("offline") && !ended.stderr.contains("gone"), "{}", ended.stderr);
    agent.configure("ssh-identity: file:~/gone\n");
    std::fs::write(agent.dir(&id).join("service-url"), "http://kynes.example.com").unwrap();
    let ended = agent.run(&["collect", &id], 2);
    assert!(ended.stderr.contains("neither https nor on a loopback address") && !ended.stderr.contains("gone"), "{}", ended.stderr);
    assert_eq!(world.gate.arrived.lock().unwrap().len(), arrived);
}

#[test]
fn no_answer_makes_the_command_print_a_secret_or_a_token() {
    let world = World::new();
    let agent = world.agent();
    let id = submit(&agent);
    let secret = agent.file(&id, "pickup-secret");
    assert_eq!((secret.len(), world.requests().len()), (43, 1), "32 bytes in base64 without padding");

    // An error that repeats the pickup secret is shown without it. `run` checks what is printed.
    let echo = |status: u16| At::Answer(status, json!({ "code": "invalid-request", "message": format!("got {secret}") }).to_string());
    for (status, code) in [(422, 1), (503, 3)] {
        world.gate.then([echo(status)]);
        let ended = agent.run(&["collect", &id], code);
        assert!(ended.stderr.contains("got <redacted>"), "{}", ended.stderr);
    }
    // A successful one that holds a secret is not shown or kept at all, and does not count as a success.
    let answer = json!({ "status": "approved", "token": format!("kynes.alice.{secret}") });
    world.gate.then([At::Answer(200, answer.to_string())]);
    let ended = agent.run(&["collect", &id, "--wait", "--json"], 3);
    assert!(ended.stderr.contains("holds a secret of this request"), "{}", ended.stderr);
    assert_eq!((ended.stdout.as_str(), agent.files(&id)), ("", names(SENT)));
    // Something that is not what Kynes answers is no answer: a status it does not have, and an approval without its token.
    for answer in [json!({ "status": "lost" }), json!({ "status": "approved" }), json!({ "status": "denied", "token": "x" }), json!([])] {
        world.gate.then([At::Answer(200, answer.to_string())]);
        agent.run(&["collect", &id], 3);
        assert_eq!(agent.files(&id), SENT, "{answer}");
    }
    agent.run(&["collect", &id], 5);
}

#[test]
fn listing_the_release_template_and_waiting_for_approval_yields_the_token_it_describes() {
    let world = World::new();
    let (created, _) = world.operate(
        Method::POST,
        "/api/templates",
        Some(&json!({
            "scope": "team", "name": "release", "label": "Release",
            "operator-choice": { "delegable": false },
            "grants": [{ "name": "merge", "value": null, "delegable": false }],
            "directives": ["Do not merge until CI is green"], "lifetime-seconds": 28_800,
        })),
    );
    assert_eq!(created, 201);
    let agent = world.agent();
    let listed = agent.run(&["templates", "--json"], 0).json();
    let shown = agent.run(&["templates", "release", "--json"], 0).json();
    assert_eq!(listed, json!([shown]));
    assert_eq!(shown["grants"][0]["value"], Value::Null);
    let printed = agent.run(&["templates", "release"], 0);
    assert!(printed.stdout.contains("--grant merge=<value> (blank)"), "{}", printed.stdout);
    assert!(printed.stdout.contains("A template grants nothing."), "{}", printed.stdout);
    agent.run(&["templates", "missing"], 1);

    let mut waiting = agent.start(&["request", "--template", "release", "--grant", "merge=wyrd-company/kynes", "--wait", "--json"]);
    let id = waiting.id.clone();
    waiting.await_line(&format!("An operator reviews it at {}/requests/{id}", world.gate.url));
    let (status, entry) = world.operate(Method::GET, &format!("/api/requests/{id}"), None);
    assert_eq!(status, 200, "{entry}");
    assert_eq!(entry["requested"]["template"]["supplied"], json!(["grants[0].value", "subject"]));
    let mut terms = entry["requested"].clone();
    terms.as_object_mut().unwrap().remove("template");
    let (status, signed) = world.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&terms));
    assert_eq!(status, 201, "{signed}");
    let ended = agent.check(waiting.wait(), 0).json();
    assert_eq!(ended["status"], "approved");
    let file = ended["token-file"].as_str().unwrap();
    let verified = agent.run(&["verify", "--token-file", file, "--grant", "merge=wyrd-company/kynes", "--json"], 0).json();
    assert_eq!(verified["directives"], json!([{ "by": "operator", "text": "Do not merge until CI is green" }]));
    assert_eq!(verified["label"], "Release");
    let time = |field: &str| OffsetDateTime::parse(verified[field].as_str().unwrap(), &Rfc3339).unwrap();
    assert_eq!(time("expires") - time("issued"), time::Duration::hours(8));
}

#[test]
fn exported_team_template_can_be_edited_submitted_and_collected_as_the_next_revision() {
    let world = World::new();
    let agent = world.agent();
    let (status, original) = world.operate(
        Method::POST,
        "/api/templates",
        Some(&json!({
            "name": "release", "scope": "team", "label": "Release",
            "grants": [{ "name": "merge", "value": null, "delegable": false }],
            "lifetime-seconds": 28_800,
        })),
    );
    assert_eq!(status, 201, "{original}");
    let exported = agent.run(&["templates", "release", "--json"], 0).json();
    assert_eq!(exported["id"], original["id"]);
    assert_eq!(exported["revision"], 1);
    let path = agent.home.path().join("release.json");
    let mut changed = exported.clone();
    changed["label"] = json!("Agent: Release");
    changed["operator-choice"] = json!({ "delegable": true });
    changed["grants"][0]["value"] = json!("wyrd-company/kynes");
    changed["directives"] = json!(["Wait for green CI."]);
    changed["limits"] = json!({ "max-tokens": 4, "valid-for-seconds": null });
    std::fs::write(&path, changed.to_string()).unwrap();

    let path = path.to_str().unwrap();
    let mut waiting = agent.start(&["request-template", "--file", path, "--wait", "--timeout", "20s", "--json"]);
    waiting.await_line("An operator reviews it at");
    let id = waiting.id.clone();
    assert_eq!(world.requests()[&id], "pending");
    let original_path = format!("/api/templates/{}", exported["id"].as_str().unwrap());
    assert_eq!(world.operate(Method::GET, &original_path, None).1, original);

    let (status, pending) = world.operate(Method::GET, &format!("/api/requests/{id}"), None);
    assert_eq!(status, 200);
    let proposed = &pending["requested"];
    for field in ["label", "grants", "directives", "limits", "lifetime-seconds", "operator-choice"] {
        assert_eq!(proposed[field], changed[field], "agent edit to {field} did not reach the stored proposal");
    }

    // Start with the operator's view of what actually reached the service.
    let approval = json!({
        "id": exported["id"], "replaces": 1, "label": "Release approved", "operator-choice": proposed["operator-choice"],
        "grants": proposed["grants"], "directives": proposed["directives"], "lifetime-seconds": proposed["lifetime-seconds"],
        "limits": proposed["limits"],
    });
    assert_eq!(world.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&approval)).0, 201);
    let result = agent.check(waiting.wait(), 0).json();
    assert_eq!(result["status"], "approved");
    assert_eq!(result["template"]["id"], exported["id"]);
    assert_eq!(result["template"]["revision"], 2);
    assert_eq!(result["template"]["label"], "Release approved");
    assert_eq!(result["template"]["operator-choice"], changed["operator-choice"]);
    assert_eq!(result["template"]["directives"], changed["directives"]);
    assert_eq!(result["template"]["grants"], changed["grants"]);
    assert_eq!(result["template"]["limits"], changed["limits"]);
    assert!(!agent.dir(&id).join("token").exists());
    assert_eq!(agent.run(&["collect", &id, "--json"], 0).json()["template"], result["template"]);
    let shown = agent.run(&["collect", &id], 0).stdout;
    for expected in ["release (revision 2)", "Release approved", "Wait for green CI."] {
        assert!(shown.contains(expected), "missing {expected:?} in {shown}");
    }
    assert_eq!(agent.run(&["templates", "release", "--json"], 0).json(), result["template"]);

    // A changed name is a local error; the old revision with the correct name is a service refusal.
    changed["name"] = json!("different");
    std::fs::write(path, changed.to_string()).unwrap();
    let before = world.requests();
    agent.run(&["request-template", "--file", path], 2);
    std::fs::write(path, exported.to_string()).unwrap();
    agent.run(&["request-template", "--file", path], 1);
    assert_eq!(world.requests(), before);
    assert_eq!(agent.kept(), [id]);
}

#[test]
fn template_proposal_from_stdin_can_be_collected_privately_or_denied() {
    let world = World::new();
    let agent = world.agent();
    let submit = || {
        let mut child = agent
            .command(&["request-template", "--file", "-", "--as", "other:proposer", "--scope", "personal", "--json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(br#"{"name":"draft","label":"Original proposal"}"#).unwrap();
        let receipt = agent.check(child.wait_with_output().unwrap().into(), 0).json();
        assert_eq!(receipt["status"], "pending");
        let id = receipt["id"].as_str().unwrap().to_owned();
        let pending = world.operate(Method::GET, &format!("/api/requests/{id}"), None).1;
        assert_eq!(pending["requested"]["requested-by"], json!({ "kind": "other", "id": "proposer" }));
        assert_eq!(pending["requested"]["scope"], "personal");
        id
    };

    let id = submit();
    let pending = agent.run(&["collect", &id, "--json"], 5);
    assert_eq!(pending.json(), json!({ "id": id, "status": "pending" }));
    assert!(pending.stderr.contains("/requests/"));
    let approval = json!({ "scope": "personal", "name": "only-alice", "label": "Alice's own terms" });
    assert_eq!(world.operate(Method::POST, &format!("/api/requests/{id}/approve"), Some(&approval)).0, 201);
    let collected = agent.run(&["collect", &id, "--json"], 0);
    assert_eq!(collected.json(), json!({ "id": id, "status": "approved", "template": null }));
    let printed = agent.run(&["collect", &id], 0).stdout;
    assert!(printed.contains("Approved as a personal template."));
    assert!(!printed.contains("only-alice") && !printed.contains("Alice's own terms"));
    assert!(!agent.dir(&id).join("token").exists());
    assert!(!agent.dir(&id).join("template").exists());

    let denied = submit();
    world.deny(&denied);
    assert_eq!(agent.run(&["collect", &denied, "--json"], 1).json()["status"], "denied");
    assert!(!agent.dir(&denied).exists());
}

#[test]
fn template_proposal_timeout_covers_input_sending_and_waiting() {
    let world = World::new();
    let agent = world.agent();
    let flags = ["request-template", "--file", "-", "--wait", "--timeout", "1s"];
    let mut child = agent.command(&flags).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let input = child.stdin.take().unwrap();
    let ended = agent.check(child.wait_with_output().unwrap().into(), 3);
    drop(input);
    assert!(ended.stderr.contains("before anything was sent"));
    assert!(agent.kept().is_empty());

    std::fs::write(agent.home.path().join("draft.json"), r#"{"name":"draft","label":"Draft"}"#).unwrap();
    world.gate.then([At::HoldAnswer]);
    let mut file_flags = flags;
    file_flags[2] = "draft.json";
    let sent_only = agent.start(&file_flags);
    let resumable = sent_only.id.clone();
    agent.check(sent_only.wait(), 3);
    assert_eq!(world.requests()[&resumable], "pending");
    assert!(agent.dir(&resumable).join("submission.json").exists());
    agent.run(&["collect", &resumable, "--json"], 5);
    assert!(!agent.dir(&resumable).join("submission.json").exists());

    let waiting = agent.start(&file_flags);
    let id = waiting.id.clone();
    agent.check(waiting.wait(), 5);
    assert_eq!(world.requests()[&id], "pending");
    assert!(agent.dir(&id).join("receipt.json").exists());
}
