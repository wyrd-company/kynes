//! Which SSH key or certificate signs the calls of the agent commands: selected as `docs/specifications/configuration.yml` says, from a file or from an SSH agent, and sent to the real service.

#[path = "support/ssh.rs"]
mod ssh;
#[path = "support/ssh_agent.rs"]
mod ssh_agent;
#[path = "support/world.rs"]
mod world;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Stdio;

use reqwest::Method;
use serde_json::{Value, json};
use ssh::{Claims, Identity, fixture, private_key};
use ssh_agent::{Asked, MockAgent, Signing};
use world::{Machine, World};

const CA: u8 = 100;

/// Publishes the public key of `ca` as OpenBao does, and returns the URL.
fn publish(ca: &Identity) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/ssh/public_key", listener.local_addr().unwrap());
    let line = format!("{}\n", ca.line());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{line}", line.len());
        }
    });
    url
}

/// The acceptance scenario of a workspace: its agent holds an unrelated key, and a certificate beside its plain key.
#[test]
fn a_certificate_from_a_trusted_ca_asks_for_a_token_without_enrollment_until_the_ca_is_removed() {
    let world = World::new();
    let ca = private_key(CA);
    let ca_id = world.trust(json!({ "label": "Workspaces", "url": publish(&Identity::of(ca.clone())) }));
    let certified = Identity::certified(1, &ca, &Claims::default());
    let agent = MockAgent::holding([
        (Identity::plain(2), "alice@laptop"),
        (Identity::plain(1), "kynes-client"),
        (certified.clone(), "kynes-client"),
    ]);
    let only_the_certificate = |world: &World| {
        let signed = agent.signed_with();
        assert!(!signed.is_empty() && signed.iter().all(|(_, blob)| *blob == certified.key.blob()), "{signed:?}");
        let sent = world.signers();
        assert!(!sent.is_empty() && sent.iter().all(|blob| *blob == certified.key.blob()), "{sent:?}");
    };
    let selectors = ["cert:comment:kynes-client".to_owned(), format!("cert:fingerprint:{}", certified.fingerprint())];
    for selector in &selectors {
        let machine = Machine::with_agent(&world, selector, &agent);
        let args = ["request", "--as", "other:x", "--label", "demo", "--grant", "merge=wyrd-company/kynes", "--wait"];
        let mut waiting = machine.command(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(waiting.stderr.take().unwrap()).lines();
        let id = lines.next().unwrap().unwrap().split([' ', ':']).nth(1).unwrap().to_owned();
        assert!(lines.next().unwrap().unwrap().contains("An operator reviews it"));
        let (_, request) = world.operate(Method::GET, &format!("/api/requests/{id}"), json!({}));
        assert_eq!(request["client"], "tools", "the principal names it, and not the comment or the key id");
        let (status, _) = world.operate(Method::POST, &format!("/api/requests/{id}/approve"), request["requested"].clone());
        assert_eq!(status, 201);
        assert!(waiting.wait().unwrap().success());
        machine.run(&["collect", &id], 0);
        only_the_certificate(&world);

        if *selector == selectors[1] {
            assert_eq!(world.operate(Method::DELETE, &format!("/api/client-cas/{ca_id}"), json!({})).0, 204);
            let (_, stderr) = machine.run(&["collect", &id], 2);
            assert!(stderr.contains(&certified.fingerprint()), "{stderr}");
            only_the_certificate(&world);
        }
    }
}

#[test]
fn a_key_of_every_kind_signs_from_a_file_and_from_an_agent_as_itself_and_with_its_certificate() {
    let world = World::new();
    world.trust(json!({ "label": "Test CA", "public-key": std::fs::read_to_string(fixture("ca.pub")).unwrap() }));
    std::thread::scope(|scope| {
        for name in ["ed25519", "p256", "p384", "p521", "rsa"] {
            let world = &world;
            scope.spawn(move || {
                let (plain, certified) = (Identity::from_fixtures(name, false), Identity::from_fixtures(name, true));
                let (status, _) = world.operate(Method::GET, "/api/client-keys", json!({}));
                assert_eq!(status, 200);
                let agent = MockAgent::holding([(plain.clone(), name), (certified.clone(), name)]);
                let fingerprint = plain.fingerprint();
                let own = |selector: &str| {
                    let machine = Machine::with_agent(world, selector, &agent);
                    for file in [name.to_owned(), format!("{name}-cert.pub")] {
                        machine.write(&file, std::fs::read(fixture(&file)).unwrap());
                    }
                    machine
                };
                // Its certificate is trusted from the start, and the key itself once it is approved.
                for selector in [format!("cert-file:~/{name}"), format!("cert:comment:{name}"), format!("cert:fingerprint:{fingerprint}")] {
                    own(&selector).run(&["templates"], 0);
                }
                for selector in [format!("file:~/{name}"), format!("plain:comment:{name}"), format!("plain:fingerprint:{fingerprint}")] {
                    let machine = own(&selector);
                    let (stdout, _) = machine.run(&["enroll"], 0);
                    assert!(stdout.contains(&fingerprint), "{stdout}");
                }
                let (_, keys) = world.operate(Method::GET, "/api/client-keys", json!({}));
                let key = keys["client-keys"].as_array().unwrap().iter().find(|key| key["fingerprint"] == fingerprint.as_str()).unwrap();
                assert_eq!(key["public-key"], plain.line());
                let approve = format!("/api/client-keys/{}/approve", key["id"].as_str().unwrap());
                assert_eq!(world.operate(Method::POST, &approve, json!({ "label": name })).0, 200);
                for selector in [format!("file:~/{name}"), format!("plain:comment:{name}")] {
                    own(&selector).run(&["templates"], 0);
                }
                let kinds: Vec<String> = agent.signed_with().into_iter().map(|(kind, _)| kind).collect();
                let certificates = kinds.iter().filter(|kind| kind.ends_with("-cert-v01@openssh.com")).count();
                assert_eq!((kinds.len(), certificates), (5, 2), "{kinds:?}");
            });
        }
    });
}

#[test]
fn a_selector_that_does_not_name_one_usable_identity_stops_the_command_before_anything_is_sent() {
    let world = World::new();
    let (wanted, certified) = (Identity::plain(1), Identity::certified(1, &private_key(CA), &Claims::default()));
    world.approve(&wanted, "workspace");
    let agent = MockAgent::holding([
        (Identity::plain(2), "alice@laptop"),
        (wanted.clone(), "kynes-client"),
        (certified, "kynes-client"),
        (Identity::plain(3), "twice"),
        (Identity::plain(4), "twice"),
    ]);
    let field = |bytes: &[u8]| [&u32::try_from(bytes.len()).unwrap().to_be_bytes()[..], bytes].concat();
    agent.add_blob([field(b"sk-ssh-ed25519@openssh.com"), field(&[1; 32]), field(b"ssh:")].concat(), b"security-key");
    agent.add_blob(b"not a key".to_vec(), b"not a key");
    let elsewhere = Identity::plain(9).fingerprint();
    let cases = [
        ("comment:kynes-client".to_owned(), "2 identities with the comment that ssh-identity selects: put cert: or plain:"),
        (format!("fingerprint:{}", wanted.fingerprint()), "2 identities with the fingerprint"),
        ("comment:twice".to_owned(), "2 identities with the comment that ssh-identity selects: select one by its fingerprint"),
        ("comment:Kynes-Client".to_owned(), "holds no key or certificate with the comment"),
        ("comment:kynes".to_owned(), "holds no key or certificate with the comment"),
        ("cert:comment:alice@laptop".to_owned(), "holds no certificate with the comment"),
        (format!("plain:fingerprint:{elsewhere}"), "holds no plain key with the fingerprint"),
        ("comment:security-key".to_owned(), "of a type that Kynes does not take"),
        ("comment:not a key".to_owned(), "of a type that Kynes does not take"),
    ];
    for (selector, says) in &cases {
        let machine = Machine::with_agent(&world, selector, &agent);
        for command in [&["templates"][..], &["enroll"], &["request", "--as", "other:x", "--label", "x", "--wait"]] {
            let (stdout, stderr) = machine.run(command, 2);
            assert!(stdout.is_empty() && stderr.contains(says), "{selector}: {stderr}");
            // What else the agent holds is nobody's business.
            assert!(!stderr.contains("laptop") || selector.contains("laptop"), "{stderr}");
        }
        assert!(!machine.home.path().join(".local/state/kynes").exists(), "nothing is kept: {selector}");
    }
    assert!(agent.calls().iter().all(|call| *call == Asked::List), "nothing was signed");
    assert!(world.signers().is_empty(), "nothing was sent");

    // Among all of that the right one is found, whatever follows it.
    Machine::with_agent(&world, "plain:comment:kynes-client", &agent).run(&["templates"], 0);
    assert_eq!(world.signers(), [wanted.key.blob()]);
}

#[test]
fn an_agent_that_will_not_sign_or_signs_wrongly_stops_the_command_and_no_other_key_is_tried() {
    let world = World::new();
    let (wanted, other) = (Identity::from_fixtures("rsa", false), Identity::plain(2));
    world.approve(&wanted, "workspace");
    world.approve(&other, "other");
    let agent = MockAgent::holding([(wanted.clone(), "kynes-client"), (other.clone(), "other")]);
    let machine = Machine::with_agent(&world, "comment:kynes-client", &agent);
    for (signing, says) in [
        (Signing::Refused, "it refused to sign"),
        (Signing::Garbage, "its signature cannot be read"),
        (Signing::With(Box::new(Identity::from_fixtures("p256", false))), "is not one of its key"),
        (Signing::OldRsa, "is not one of its key, or of an algorithm that is accepted"),
    ] {
        agent.signs(signing);
        let (_, stderr) = machine.run(&["templates"], 2);
        assert!(stderr.contains(says), "{stderr}");
        assert!(agent.signed_with().iter().all(|(_, blob)| *blob == wanted.key.blob()));
    }
    assert!(world.signers().is_empty(), "nothing was sent");

    // A request that was stored stays, and goes on once the agent signs again.
    agent.signs(Signing::Good);
    let (stdout, _) = machine.run(&["request", "--as", "other:x", "--label", "x", "--json"], 0);
    let id = serde_json::from_str::<Value>(&stdout).unwrap()["id"].as_str().unwrap().to_owned();
    agent.signs(Signing::Refused);
    machine.run(&["collect", &id], 2);
    agent.signs(Signing::Good);
    machine.run(&["collect", &id], 5);
}

#[test]
fn a_socket_that_is_no_agent_is_named() {
    let world = World::new();
    let mut machine = Machine::new(&world, "comment:kynes-client");
    assert!(machine.run(&["templates"], 2).1.contains("SSH_AUTH_SOCK is not set"));
    machine.env.insert("SSH_AUTH_SOCK", String::new());
    assert!(machine.run(&["templates"], 2).1.contains("SSH_AUTH_SOCK is not set"));
    machine.env.insert("SSH_AUTH_SOCK", "gone.sock".to_owned());
    assert!(machine.run(&["templates"], 2).1.contains("the SSH agent on gone.sock cannot be used"));
    // One that hangs up, and one that promises more than an agent says.
    for (name, answer) in [("silent.sock", &b""[..]), ("long.sock", b"\xff\xff\xff\xff")] {
        let listener = std::os::unix::net::UnixListener::bind(machine.home.path().join(name)).unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 5]);
                let _ = stream.write_all(answer);
            }
        });
        machine.env.insert("SSH_AUTH_SOCK", name.to_owned());
        let (_, stderr) = machine.run(&["templates"], 2);
        assert!(stderr.contains(&format!("the SSH agent on {name} cannot be used")), "{stderr}");
    }
    assert!(world.signers().is_empty());
}

#[test]
fn a_key_file_that_cannot_be_used_is_named_and_none_of_it_is_printed() {
    let world = World::new();
    let read = |name: &str| std::fs::read(fixture(name)).unwrap();
    let machine = Machine::new(&world, "comment:unused");
    machine.write("encrypted", read("encrypted"));
    machine.write("public", read("ed25519.pub"));
    machine.write("pem", "-----BEGIN PRIVATE KEY-----\naHVudGVyMg==\n-----END PRIVATE KEY-----\n");
    machine.write("alone", read("ed25519"));
    machine.write("mismatched", read("ed25519"));
    machine.write("mismatched-cert.pub", read("p256-cert.pub"));
    machine.write("plain", read("ed25519"));
    machine.write("plain-cert.pub", read("ed25519.pub"));
    for (selector, says) in [
        ("file:gone", "gone: No such file"),
        ("file:encrypted", "has a passphrase: add it to an SSH agent"),
        ("cert-file:encrypted", "has a passphrase"),
        ("file:public", "is not an OpenSSH private key"),
        ("file:pem", "is not an OpenSSH private key"),
        ("cert-file:alone", "alone-cert.pub: No such file"),
        ("cert-file:mismatched", "mismatched-cert.pub is for another key"),
        ("cert-file:plain", "plain-cert.pub is not an OpenSSH certificate"),
    ] {
        let (stdout, stderr) = machine.run(&["templates", "--ssh-identity", selector], 2);
        assert!(stdout.is_empty() && stderr.contains(says), "{selector}: {stderr}");
        assert!(!stderr.contains("aHVudGVyMg") && !stderr.contains("BEGIN PRIVATE"), "{stderr}");
    }
    assert!(world.signers().is_empty());
}

#[test]
fn a_service_that_is_published_under_a_path_gets_that_path_signed() {
    let world = World::at("/at/kynes");
    let key = Identity::plain(1);
    world.approve(&key, "workspace");
    let machine = Machine::new(&world, "file:key");
    machine.write(".config/kynes/key", key.file());
    machine.run(&["templates"], 0);
    machine.run(&["templates", "--service-url", &format!("{}/", world.url)], 0);
    let (stdout, _) = machine.run(&["request", "--as", "other:x", "--label", "x", "--json"], 0);
    let id = serde_json::from_str::<Value>(&stdout).unwrap()["id"].as_str().unwrap().to_owned();
    machine.run(&["collect", &id], 5);
}
