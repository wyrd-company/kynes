//! The real service in this process, and a machine that runs the command line against it.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::Request;
use axum::middleware::{self, Next};
use kynes::agent_auth::Envelope;
use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::server::custody::Memory;
use kynes::server::store::Store;
use kynes::server::{Service, router};
use reqwest::{Method, Url};
use serde_json::{Value, json};
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::runtime::Runtime;

use crate::ssh::{Identity, approve_in};
use crate::ssh_agent::MockAgent;

const COOKIE_KEY: &str = "a cookie key for the tests, at least 32 bytes";

/// The real service, with an operator `alice`, that writes down which key or certificate signed each agent call.
pub struct World {
    pub runtime: Runtime,
    state: TempDir,
    pub url: String,
    /// The blob of the key or the certificate in the envelope of each agent call.
    signers: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl World {
    /// A service that is published under `path`, behind a proxy that takes the path off.
    pub fn at(path: &'static str) -> World {
        let runtime = Runtime::new().unwrap();
        let state = tempfile::tempdir().unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}{path}", listener.local_addr().unwrap());
        let store = Store::open(state.path()).unwrap();
        let service = Service::new(store, Arc::new(Memory::new()), World::sessions(&url)).with_loopback_client_cas();
        let signers: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let seen = signers.clone();
        let note = move |request: Request, next: Next| {
            if let Some(value) = request.headers().get("kynes-signature") {
                seen.lock().unwrap().push(Envelope::from_header(value.to_str().unwrap()).unwrap().key().blob());
            }
            next.run(request)
        };
        let app = router(Arc::new(service)).layer(middleware::from_fn(note));
        let app = if path.is_empty() { app } else { Router::new().nest_service(path, app) };
        runtime.spawn(async move { axum::serve(listener, app).await });
        let world = World { runtime, state, url, signers };
        assert_eq!(world.operate(Method::POST, "/api/key", json!({})).0, 201);
        world
    }

    pub fn new() -> World {
        World::at("")
    }

    pub fn sessions(url: &str) -> Sessions {
        let key = SecretSource::Value(SecretString::new(COOKIE_KEY.to_owned()));
        Sessions::new(Secret { source: key, dir: Default::default() }, &Url::parse(url).unwrap())
    }

    pub fn operate(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        kynes::config::vault::ensure_tls_provider();
        let url = Url::parse(&self.url).unwrap();
        self.runtime.block_on(async {
            let cookie = World::sessions(&self.url).start("alice", OffsetDateTime::now_utc()).await.unwrap();
            let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .request(method, format!("{}{path}", self.url))
                .header("Cookie", cookie.to_str().unwrap().split(';').next().unwrap())
                .header("Origin", url.origin().ascii_serialization())
                .header("Kynes-Operator", "alice")
                .header("Content-Type", "application/json")
                .body(body.to_string())
                .send()
                .await
                .unwrap();
            (response.status().as_u16(), serde_json::from_slice(&response.bytes().await.unwrap()).unwrap_or(Value::Null))
        })
    }

    pub fn approve(&self, key: &Identity, name: &str) {
        approve_in(&self.state.path().join("kynes.db"), key, name);
    }

    pub fn trust(&self, body: Value) -> String {
        let (status, added) = self.operate(Method::POST, "/api/client-cas", body);
        assert_eq!(status, 201, "{added}");
        added["id"].as_str().unwrap().to_owned()
    }

    /// The blobs that signed the calls since this was last asked.
    pub fn signers(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.signers.lock().unwrap())
    }
}

/// A machine that runs the command line against `world`.
pub struct Machine {
    pub home: TempDir,
    pub env: BTreeMap<&'static str, String>,
}

impl Machine {
    pub fn new(world: &World, identity: &str) -> Machine {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/kynes");
        std::fs::create_dir_all(&config).unwrap();
        // The selector is quoted as JSON is, which YAML takes.
        std::fs::write(config.join("client.yml"), format!("service-url: {}\nssh-identity: {}\n", world.url, json!(identity))).unwrap();
        Machine { home, env: BTreeMap::new() }
    }

    pub fn with_agent(world: &World, identity: &str, agent: &MockAgent) -> Machine {
        let mut machine = Machine::new(world, identity);
        machine.env.insert("SSH_AUTH_SOCK", agent.socket().to_owned());
        machine
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command.args(args).env_clear().env("HOME", self.home.path()).envs(&self.env).current_dir(self.home.path()).stdin(Stdio::null());
        command
    }

    /// Runs `kynes`, which has to exit with `code`, and returns its output.
    #[track_caller]
    pub fn run(&self, args: &[&str], code: i32) -> (String, String) {
        let Output { status, stdout, stderr } = self.command(args).output().unwrap();
        let (stdout, stderr) = (String::from_utf8(stdout).unwrap(), String::from_utf8(stderr).unwrap());
        assert_eq!(status.code(), Some(code), "stdout:\n{stdout}\nstderr:\n{stderr}");
        (stdout, stderr)
    }

    pub fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        std::fs::write(self.home.path().join(name), text).unwrap();
    }
}
