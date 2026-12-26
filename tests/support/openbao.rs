//! The OpenBao development server that `task test:openbao` starts in Docker, and `kynes serve` run against it.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use kynes::config::vault::ensure_tls_provider;
use reqwest::Method;
use serde_json::{Value, json};

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set: run this test with `task test:openbao`"))
}

/// OpenBao's HTTP API, as its root.
pub struct OpenBao {
    pub http: reqwest::Client,
    pub address: String,
    root: String,
}

impl OpenBao {
    /// The development server that `task test:openbao` started.
    pub fn from_environment() -> OpenBao {
        ensure_tls_provider();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        OpenBao { http, address: required("KYNES_TEST_OPENBAO_ADDR"), root: required("KYNES_TEST_OPENBAO_TOKEN") }
    }

    pub async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Value {
        let mut request = self.http.request(method.clone(), format!("{}/v1/{path}", self.address)).header("X-Vault-Token", &self.root);
        if let Some(body) = body {
            request = request.header("Content-Type", "application/json").body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        assert!(status.is_success(), "OpenBao answered {status} to {method} {path}: {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// An AppRole whose policy can create, read and update the keys under `secret/kynes/operators/`, and nothing else beyond OpenBao's default policy: its role id and a secret id.
    pub async fn approle(&self) -> (String, String) {
        self.call(Method::POST, "sys/auth/approle", Some(json!({ "type": "approle" }))).await;
        let policy = r#"path "secret/data/kynes/operators/*" { capabilities = ["create", "read", "update"] }"#;
        self.call(Method::PUT, "sys/policies/acl/kynes", Some(json!({ "policy": policy }))).await;
        self.call(Method::POST, "auth/approle/role/kynes", Some(json!({ "token_policies": ["kynes"], "token_ttl": "10m" }))).await;
        let role_id = self.call(Method::GET, "auth/approle/role/kynes/role-id", None).await["data"]["role_id"].as_str().unwrap().to_owned();
        let secret_id =
            self.call(Method::POST, "auth/approle/role/kynes/secret-id", None).await["data"]["secret_id"].as_str().unwrap().to_owned();
        (role_id, secret_id)
    }
}

/// A running `kynes serve` whose standard output and error are collected.
pub struct Running {
    child: Child,
    pub address: String,
    output: Arc<Mutex<String>>,
    readers: Vec<thread::JoinHandle<()>>,
}

impl Running {
    pub fn start(mut command: Command) -> Running {
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        stderr.read_line(&mut line).unwrap();
        let output = Arc::new(Mutex::new(line.clone()));
        let Some(address) = line.trim().strip_prefix("listening on http://").map(str::to_owned) else {
            let _ = child.kill();
            let mut rest = String::new();
            let _ = stderr.read_to_string(&mut rest);
            panic!("kynes serve did not start: {line}{rest}");
        };
        let mut readers = Vec::new();
        let mut collect = |mut source: Box<dyn Read + Send>| {
            let output = output.clone();
            readers.push(thread::spawn(move || {
                let mut text = String::new();
                let _ = source.read_to_string(&mut text);
                output.lock().unwrap().push_str(&text);
            }));
        };
        collect(Box::new(stderr));
        collect(Box::new(child.stdout.take().unwrap()));
        Running { child, address, output, readers }
    }

    /// Stops the service and returns everything it wrote.
    pub fn stop(mut self) -> String {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
        self.output.lock().unwrap().clone()
    }
}
