//! Agents that sign with user certificates from a real OpenBao's SSH CA, and the service that fetches the CA's public key from it: `/v1/ssh/public_key`, as OpenBao publishes it to anyone.
//!
//! The service runs in this process, because `kynes serve` fetches over HTTPS alone and the development server has none. It is ignored by `task test` and `cargo test`, which need neither Docker nor the network. `task test:openbao` runs it.

#[path = "support/openbao.rs"]
mod openbao;
#[path = "support/ssh.rs"]
mod ssh;
#[path = "support/ssh_agent.rs"]
mod ssh_agent;
#[path = "support/world.rs"]
mod world;

use openbao::OpenBao;
use reqwest::Method;
use serde_json::{Value, json};
use ssh::Identity;
use tokio::runtime::Runtime;
use world::{Machine, World};

/// OpenBao's SSH secrets engine at a mount of its own, as an administrator sets it up for machines that agents run on.
struct SshCa {
    openbao: OpenBao,
    runtime: Runtime,
}

const MOUNT: &str = "ssh-clients";

impl SshCa {
    fn new() -> SshCa {
        let ca = SshCa { openbao: OpenBao::from_environment(), runtime: Runtime::new().unwrap() };
        ca.call(Method::POST, &format!("sys/mounts/{MOUNT}"), Some(json!({ "type": "ssh" })));
        ca.make_a_key();
        let role = json!({
            "key_type": "ca", "allow_user_certificates": true, "allowed_users": "tools,build-box", "default_user": "tools", "ttl": "10m",
            "default_extensions": { "permit-pty": "" },
        });
        ca.call(Method::POST, &format!("{MOUNT}/roles/agents"), Some(role));
        ca.call(Method::POST, &format!("{MOUNT}/roles/anyone"), Some(json!({
            "key_type": "ca", "allow_user_certificates": true, "allow_host_certificates": true, "allowed_users": "*", "allowed_domains": "*",
            "allow_bare_domains": true, "allowed_critical_options": "force-command", "ttl": "10m",
        })));
        ca
    }

    fn call(&self, method: Method, path: &str, body: Option<Value>) -> Value {
        self.runtime.block_on(self.openbao.call(method, path, body))
    }

    fn make_a_key(&self) {
        self.call(Method::POST, &format!("{MOUNT}/config/ca"), Some(json!({ "generate_signing_key": true })));
    }

    /// Replaces the CA's key, as a rotation does.
    fn rotate(&self) {
        self.call(Method::DELETE, &format!("{MOUNT}/config/ca"), None);
        self.make_a_key();
    }

    fn url(&self) -> String {
        format!("{}/v1/{MOUNT}/public_key", self.openbao.address)
    }

    /// Writes `key` and a certificate for it to `machine` as `name`, which the role `role` signs with what `wanted` says.
    fn certify(&self, machine: &Machine, name: &str, key: &Identity, role: &str, wanted: Value) {
        let mut body = wanted;
        body["public_key"] = json!(key.line());
        let signed = self.call(Method::POST, &format!("{MOUNT}/sign/{role}"), Some(body));
        machine.write(name, key.file());
        machine.write(&format!("{name}-cert.pub"), signed["data"]["signed_key"].as_str().unwrap());
    }
}

#[test]
#[ignore = "needs an OpenBao development server in Docker: run `task test:openbao`"]
fn agents_sign_with_certificates_from_openbao_whose_ca_key_the_service_fetches_and_fetches_again() {
    let ca = SshCa::new();
    let world = World::new();
    let ca_id = world.trust(json!({ "label": "OpenBao", "url": ca.url(), "allowed-principals": ["tools", "build-box"] }));
    let machine = Machine::new(&world, "cert-file:~/key");
    let key = Identity::random();
    ca.certify(&machine, "key", &key, "agents", json!({ "valid_principals": "build-box" }));
    let request = ["request", "--as", "other:x", "--label", "demo", "--json"];
    let submit = |machine: &Machine| {
        let (stdout, _) = machine.run(&request, 0);
        serde_json::from_str::<Value>(&stdout).unwrap()["id"].as_str().unwrap().to_owned()
    };
    let id = submit(&machine);
    let (_, seen) = world.operate(Method::GET, &format!("/api/requests/{id}"), json!({}));
    assert_eq!(seen["client"], "build-box");

    // What OpenBao signs when a role lets it, and Kynes does not take.
    let too_much = [
        ("two principals", json!({ "valid_principals": "tools,build-box" })),
        ("another principal", json!({ "valid_principals": "root" })),
        ("a wildcard", json!({ "valid_principals": "*" })),
        ("a host certificate", json!({ "valid_principals": "tools", "cert_type": "host" })),
        ("a critical option", json!({ "valid_principals": "tools", "critical_options": { "force-command": "true" } })),
    ];
    for (what, wanted) in too_much {
        ca.certify(&machine, "bad", &key, "anyone", wanted);
        let (_, stderr) = machine.run(&["templates", "--ssh-identity", "cert-file:~/bad"], 2);
        assert!(stderr.contains("refused the SSH identity"), "{what}: {stderr}");
    }

    // After a rotation the first certificate from the new key has the service fetch it, and the old one ends with its key.
    ca.rotate();
    machine.run(&["templates"], 0);
    let renewed = Machine::new(&world, "cert-file:~/key");
    ca.certify(&renewed, "key", &key, "agents", json!({}));
    let id = submit(&renewed);
    assert_eq!(world.operate(Method::GET, &format!("/api/requests/{id}"), json!({})).1["client"], "tools");
    machine.run(&["templates"], 2);

    // Without the CA nothing of it counts, and no fetch brings it back.
    assert_eq!(world.operate(Method::DELETE, &format!("/api/client-cas/{ca_id}"), json!({})).0, 204);
    renewed.run(&["templates"], 2);
    renewed.run(&["collect", &id], 2);
    assert_eq!(world.operate(Method::GET, "/api/client-cas", json!({})).1, json!({ "client-cas": [] }));
}
