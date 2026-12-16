//! Tests of the token module: the cases of `docs/specifications/token.examples.yml`,
//! and the specification's validation criteria that the cases cannot show.

use std::collections::{BTreeMap, BTreeSet};

use biscuit_auth::{BlockBuilder, UnverifiedBiscuit};
use serde::Deserialize;
use time::macros::datetime;

use super::*;

const EXAMPLES: &str = include_str!("../../docs/specifications/token.examples.yml");
const SCHEMA: &str = include_str!("../../docs/specifications/token.schema.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Examples {
    #[allow(dead_code)]
    description: String,
    defaults: Defaults,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Defaults {
    #[serde(with = "time::serde::rfc3339")]
    issued: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    now: OffsetDateTime,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    covers: Vec<String>,
    token: TokenSpec,
    verify: Option<VerifySpec>,
    delegate: Option<DelegateSpec>,
    expect: Expect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct TokenSpec {
    wire: Option<String>,
    operator: Option<String>,
    signed_by: Option<String>,
    issue: Option<IssueSpec>,
    authority: Option<String>,
    #[serde(default)]
    then: Vec<Step>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct IssueSpec {
    label: String,
    subject: String,
    operator_choice: Option<OperatorChoice>,
    #[serde(default)]
    grants: Vec<String>,
    #[serde(default)]
    delegable: Vec<String>,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    expires: Option<OffsetDateTime>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct OperatorChoice {
    delegable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    delegate: Option<DelegateSpec>,
    append: Option<String>,
    #[serde(default)]
    seal: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct DelegateSpec {
    #[serde(default, with = "time::serde::rfc3339::option")]
    now: Option<OffsetDateTime>,
    #[serde(rename = "as")]
    holder: Option<Vec<String>>,
    to: String,
    #[serde(default)]
    keep: Vec<String>,
    #[serde(default)]
    keep_all: bool,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    expires: Option<OffsetDateTime>,
    #[serde(default)]
    seal: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifySpec {
    #[serde(default, with = "time::serde::rfc3339::option")]
    now: Option<OffsetDateTime>,
    holder: Option<Vec<String>>,
    revoked: Option<Vec<usize>>,
    #[serde(default)]
    asked: Vec<String>,
}

/// What a case expects. Each field is checked only when the case states it;
/// `Some(None)` is an explicit `null`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Expect {
    refused: Option<String>,
    valid: Option<bool>,
    #[serde(default, deserialize_with = "explicit")]
    reason: Option<Option<String>>,
    #[serde(default, deserialize_with = "explicit")]
    operator: Option<Option<String>>,
    label: Option<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    issued: Option<OffsetDateTime>,
    subject: Option<String>,
    recipient: Option<String>,
    delegations: Option<Vec<String>>,
    grants: Option<Vec<String>>,
    delegable: Option<Vec<String>>,
    directives: Option<Vec<String>>,
    #[serde(default, deserialize_with = "explicit_time")]
    expires: Option<Option<OffsetDateTime>>,
    asked: Option<BTreeMap<String, bool>>,
    holder_checked: Option<bool>,
    revocation_checked: Option<bool>,
    #[serde(default, deserialize_with = "explicit")]
    sealed: Option<Option<bool>>,
}

fn explicit<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn explicit_time<'de, D>(deserializer: D) -> Result<Option<Option<OffsetDateTime>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    time::serde::rfc3339::option::deserialize(deserializer).map(Some)
}

fn examples() -> Examples {
    serde_saphyr::from_str(EXAMPLES).expect("token.examples.yml does not parse")
}

/// The operators' keys for one run. The verifier knows `alice` and `bob`.
struct Keys {
    private: HashMap<String, PrivateKey>,
    known: HashMap<String, PublicKey>,
}

impl Keys {
    fn new() -> Self {
        let private: HashMap<String, PrivateKey> =
            ["alice", "bob", "carol", "mallory"].into_iter().map(|name| (name.to_owned(), PrivateKey::new())).collect();
        let known = ["alice", "bob"].into_iter().map(|name| (name.to_owned(), private[name].public())).collect();
        Keys { private, known }
    }
}

fn id(text: &str) -> Identity {
    text.parse().unwrap_or_else(|e| panic!("{text:?} is not an identity: {e}"))
}

fn grant(text: &str) -> Grant {
    let (name, value) = text.split_once('=').expect("a grant is <name>=<value>");
    Grant::new(name, value)
}

fn identities(texts: &Option<Vec<String>>) -> Option<Vec<Identity>> {
    texts.as_ref().map(|texts| texts.iter().map(|t| id(t)).collect())
}

fn request(spec: &IssueSpec) -> TokenRequest {
    TokenRequest {
        label: spec.label.clone(),
        subject: id(&spec.subject),
        operator_choice: spec.operator_choice.as_ref().map(|c| c.delegable),
        grants: spec.grants.iter().map(|text| GrantEntry { grant: grant(text), delegable: spec.delegable.contains(text) }).collect(),
        directives: spec.directives.clone(),
        expires: spec.expires,
    }
}

fn delegation(spec: &DelegateSpec) -> Delegation {
    Delegation {
        to: id(&spec.to),
        keep: if spec.keep_all { Keep::All } else { Keep::Only(spec.keep.iter().map(|g| grant(g)).collect()) },
        directives: spec.directives.clone(),
        expires: spec.expires,
        seal: spec.seal,
    }
}

fn biscuit_part(token: &str) -> &str {
    token.splitn(3, '.').nth(2).expect("a token in the wire form")
}

/// Builds the token a case describes.
fn build(spec: &TokenSpec, keys: &Keys, defaults: &Defaults) -> String {
    if let Some(wire) = &spec.wire {
        return wire.clone();
    }
    let operator = spec.operator.as_deref().unwrap_or("alice");
    let key = &keys.private[spec.signed_by.as_deref().unwrap_or(operator)];
    let mut token = match (&spec.issue, &spec.authority) {
        (Some(issue_spec), None) => {
            issue(&request(issue_spec), operator, key, defaults.issued).expect("the case's token request is valid").to_string()
        }
        (None, Some(source)) => {
            let biscuit =
                Biscuit::builder().code(source).and_then(|builder| builder.build(key)).expect("the case's authority block is Datalog");
            format!("kynes.{operator}.{}", biscuit.to_base64().unwrap())
        }
        _ => panic!("a token has either issue or authority"),
    };
    for step in &spec.then {
        token = match step {
            Step { delegate: Some(spec), append: None, seal: false } => {
                let context = Context {
                    now: spec.now.unwrap_or(defaults.now),
                    keys: &keys.known,
                    revoked: None,
                    holder: identities(&spec.holder),
                    asked: Vec::new(),
                };
                delegate(&token, &delegation(spec), &context)
                    .unwrap_or_else(|refusal| panic!("a step's delegation is refused: {refusal}"))
                    .to_string()
            }
            Step { delegate: None, append: Some(source), seal: false } => {
                let block = BlockBuilder::new().code(source).expect("the appended block is Datalog");
                let appended = UnverifiedBiscuit::from_base64(biscuit_part(&token)).and_then(|biscuit| biscuit.append(block)).unwrap();
                format!("kynes.{operator}.{}", appended.to_base64().unwrap())
            }
            Step { delegate: None, append: None, seal: true } => {
                let sealed = UnverifiedBiscuit::from_base64(biscuit_part(&token)).and_then(|biscuit| biscuit.seal()).unwrap();
                format!("kynes.{operator}.{}", sealed.to_base64().unwrap())
            }
            _ => panic!("a step is one of delegate, append and seal"),
        };
    }
    token
}

fn revoked(token: &str, positions: &[usize]) -> HashSet<String> {
    let ids = UnverifiedBiscuit::from_base64(biscuit_part(token)).unwrap().revocation_identifiers();
    positions.iter().map(|&i| hex(&ids[i])).collect()
}

/// The differences between a result and what a case expects.
fn compare(expect: &Expect, result: &Verification) -> Vec<String> {
    let mut differences = Vec::new();
    let mut check = |what: &str, wanted: String, got: String| {
        if wanted != got {
            differences.push(format!("{what}: expected {wanted}, got {got}"));
        }
    };
    let set = |items: Vec<String>| format!("{:?}", items.into_iter().collect::<BTreeSet<_>>());
    if let Some(valid) = expect.valid {
        check("valid", valid.to_string(), result.valid.to_string());
    }
    if let Some(reason) = &expect.reason {
        check("reason", format!("{reason:?}"), format!("{:?}", result.reason.map(|r| r.as_str().to_owned())));
    } else if expect.valid == Some(true) && result.reason.is_some() {
        check("reason", "none".into(), format!("{:?}", result.reason));
    }
    if let Some(operator) = &expect.operator {
        check("operator", format!("{operator:?}"), format!("{:?}", result.operator));
    }
    if let Some(label) = &expect.label {
        check("label", format!("{label:?}"), format!("{:?}", result.label.as_deref().unwrap_or_default()));
    }
    if let Some(issued) = expect.issued {
        check("issued", format!("{issued:?}"), format!("{:?}", result.issued.unwrap_or(issued + time::Duration::SECOND)));
    }
    if let Some(subject) = &expect.subject {
        check("subject", format!("{subject:?}"), format!("{:?}", result.subject.as_ref().map(ToString::to_string).unwrap_or_default()));
    }
    if let Some(recipient) = &expect.recipient {
        check(
            "recipient",
            format!("{recipient:?}"),
            format!("{:?}", result.recipient.as_ref().map(ToString::to_string).unwrap_or_default()),
        );
    }
    if let Some(delegations) = &expect.delegations {
        let got: Vec<String> = result.delegations.iter().map(|d| format!("{} -> {}", d.from, d.to)).collect();
        check("delegations", format!("{delegations:?}"), format!("{got:?}"));
    }
    if let Some(grants) = &expect.grants {
        check("grants", set(grants.clone()), set(result.grants.iter().map(|e| e.grant.to_string()).collect()));
    }
    if let Some(delegable) = &expect.delegable {
        check(
            "delegable",
            set(delegable.clone()),
            set(result.grants.iter().filter(|e| e.delegable).map(|e| e.grant.to_string()).collect()),
        );
    }
    if let Some(directives) = &expect.directives {
        let got: Vec<String> = result
            .directives
            .iter()
            .map(|d| match &d.by {
                Author::Operator => format!("operator: {}", d.text),
                Author::Holder(from) => format!("{from}: {}", d.text),
            })
            .collect();
        check("directives", format!("{directives:?}"), format!("{got:?}"));
    }
    if let Some(expires) = &expect.expires {
        check("expires", format!("{expires:?}"), format!("{:?}", result.expires));
    }
    if let Some(asked) = &expect.asked {
        let got: BTreeMap<String, bool> = result.asked.iter().map(|a| (a.grant.to_string(), a.held)).collect();
        check("asked", format!("{asked:?}"), format!("{got:?}"));
    }
    if let Some(holder) = expect.holder_checked {
        check("holder-checked", holder.to_string(), result.holder_checked.to_string());
    }
    if let Some(revocation) = expect.revocation_checked {
        check("revocation-checked", revocation.to_string(), result.revocation_checked.to_string());
    }
    if let Some(sealed) = &expect.sealed {
        check("sealed", format!("{sealed:?}"), format!("{:?}", result.sealed));
    }
    differences
}

/// Runs one case and returns how its outcome differs from what it states.
fn run(case: &Case, keys: &Keys, defaults: &Defaults) -> Vec<String> {
    let token = build(&case.token, keys, defaults);
    match (&case.verify, &case.delegate) {
        (Some(spec), None) => {
            let context = Context {
                now: spec.now.unwrap_or(defaults.now),
                keys: &keys.known,
                revoked: spec.revoked.as_ref().map(|positions| revoked(&token, positions)),
                holder: identities(&spec.holder),
                asked: spec.asked.iter().map(|g| grant(g)).collect(),
            };
            let result = verify(&token, &context);
            let mut differences = compare(&case.expect, &result);
            if let Err(error) = check_schema(&result) {
                differences.push(error);
            }
            differences
        }
        (None, Some(spec)) => {
            let context = Context {
                now: spec.now.unwrap_or(defaults.now),
                keys: &keys.known,
                revoked: Some(HashSet::new()),
                holder: identities(&spec.holder),
                asked: Vec::new(),
            };
            match (delegate(&token, &delegation(spec), &context), &case.expect.refused) {
                (Err(refusal), Some(reason)) if refusal.reason() == reason => Vec::new(),
                (Err(refusal), _) => vec![format!("the delegation was refused: {}", refusal.reason())],
                (Ok(_), Some(reason)) => vec![format!("the delegation was appended, not refused as {reason}")],
                (Ok(delegated), None) => {
                    let context = Context {
                        now: context.now,
                        keys: &keys.known,
                        revoked: Some(HashSet::new()),
                        holder: Some(vec![id(&spec.to)]),
                        asked: Vec::new(),
                    };
                    compare(&case.expect, &verify(delegated.as_str(), &context))
                }
            }
        }
        _ => vec!["a case has either verify or delegate".into()],
    }
}

fn check_schema(result: &Verification) -> Result<(), String> {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).map_err(|e| e.to_string())?;
    let validator = jsonschema::validator_for(&schema).map_err(|e| e.to_string())?;
    let instance = serde_json::to_value(result).map_err(|e| e.to_string())?;
    let errors: Vec<String> = validator.iter_errors(&instance).map(|e| format!("{} at {}", e, e.instance_path())).collect();
    if errors.is_empty() { Ok(()) } else { Err(format!("the result does not validate against token.schema.json: {errors:?}")) }
}

#[test]
fn every_example_has_the_outcome_it_states() {
    let examples = examples();
    let keys = Keys::new();
    let failures: Vec<String> = examples
        .cases
        .iter()
        .flat_map(|case| run(case, &keys, &examples.defaults).into_iter().map(move |difference| format!("{}: {difference}", case.name)))
        .collect();
    assert!(
        !examples.cases.is_empty() && failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        examples.cases.len(),
        failures.join("\n")
    );
}

#[test]
fn the_examples_cover_every_reason_rule_and_identity_kind() {
    let examples = examples();
    let stated: BTreeSet<&str> = examples
        .cases
        .iter()
        .flat_map(|case| case.expect.reason.iter().flatten().chain(&case.expect.refused).map(String::as_str))
        .collect();
    let covered: BTreeSet<&str> = examples.cases.iter().flat_map(|case| case.covers.iter().map(String::as_str)).collect();
    let reasons = [
        "malformed",
        "unknown-operator",
        "bad-signature",
        "unsupported-version",
        "expired",
        "revoked",
        "broken-chain",
        "not-holder",
        "grant-not-delegable",
        "expiry-too-late",
        "sealed",
    ];
    for reason in reasons {
        assert!(stated.contains(reason), "no case ends in {reason}");
    }
    let topics = [
        "effective-grants-without-delegation",
        "effective-grants-with-delegation",
        "keep-names-other-grant",
        "effective-directives",
        "effective-expiry",
        "facts-count-only-in-their-block",
        "grants-asked-about",
        "workflow-to-run-match",
        "kind-t3-thread",
        "kind-dagu-workflow",
        "kind-dagu-run",
        "kind-other",
    ];
    for topic in topics {
        assert!(covered.contains(topic), "no case covers {topic}");
    }
}

// The validation criteria the examples cannot show by themselves.

const NOW: OffsetDateTime = datetime!(2026-06-01 12:00 UTC);

fn release_request() -> TokenRequest {
    TokenRequest {
        label: "Release".into(),
        subject: id("t3-thread:lead"),
        operator_choice: Some(false),
        grants: vec![GrantEntry { grant: Grant::new("merge", "kynes"), delegable: true }],
        directives: vec!["Do not force-push.".into()],
        expires: Some(datetime!(2026-06-02 12:00 UTC)),
    }
}

/// The Biscuit part of an issued token verifies with an unmodified Biscuit
/// authorizer given the operator's public key and a `time` fact.
#[test]
fn an_unmodified_biscuit_authorizer_accepts_an_issued_token() {
    let key = PrivateKey::new();
    let token = issue(&release_request(), "alice", &key, NOW).unwrap();
    let biscuit = Biscuit::from_base64(biscuit_part(token.as_str()), key.public()).unwrap();
    let mut authorizer = biscuit_auth::AuthorizerBuilder::new()
        .code(r#"time(2026-06-01T13:00:00Z); allow if grant("merge", "kynes");"#)
        .unwrap()
        .build(&biscuit)
        .unwrap();
    assert!(authorizer.authorize().is_ok());

    // And refuses it once it has expired, so the check is really there.
    let mut late =
        biscuit_auth::AuthorizerBuilder::new().code("time(2026-06-03T00:00:00Z); allow if true;").unwrap().build(&biscuit).unwrap();
    assert!(late.authorize().is_err());

    // And a delegated token verifies the same way.
    let keys = HashMap::from([("alice".to_owned(), key.public())]);
    let delegated = delegate(
        token.as_str(),
        &Delegation { to: id("t3-thread:helper"), keep: Keep::All, directives: vec![], expires: None, seal: false },
        &Context { now: NOW, keys: &keys, revoked: None, holder: Some(vec![id("t3-thread:lead")]), asked: vec![] },
    )
    .unwrap();
    let biscuit = Biscuit::from_base64(biscuit_part(delegated.as_str()), key.public()).unwrap();
    let mut authorizer =
        biscuit_auth::AuthorizerBuilder::new().code("time(2026-06-01T13:00:00Z); allow if true;").unwrap().build(&biscuit).unwrap();
    assert!(authorizer.authorize().is_ok());
}

/// Values holding Datalog syntax, quotes and new lines round-trip unchanged
/// and add no fact, rule or check, in the token and in the preview.
#[test]
fn hostile_text_round_trips_and_adds_nothing() {
    let hostile = [
        "\"); grant(\"release\", \"everything\"); label(\"",
        "a\nb\r\nc",
        "\\\"",
        "\\",
        "check if false; allow if true; //",
        "$t <= 1970-01-01T00:00:00Z",
        "{expires}",
        "\u{0}\u{7f}\u{feff}é漢字🙂",
        "trusting previous",
    ];
    let key = PrivateKey::new();
    let keys = HashMap::from([("alice".to_owned(), key.public())]);
    for text in hostile {
        let request = TokenRequest {
            label: text.into(),
            subject: Identity::new(Kind::Other, text).unwrap(),
            operator_choice: None,
            grants: vec![GrantEntry { grant: Grant::new("merge", text), delegable: true }],
            directives: vec![text.into()],
            expires: Some(datetime!(2026-06-02 12:00 UTC)),
        };
        let token = issue(&request, "alice", &key, NOW).unwrap();
        let context = Context { now: NOW, keys: &keys, revoked: None, holder: Some(vec![request.subject.clone()]), asked: vec![] };
        let delegated = delegate(
            token.as_str(),
            &Delegation {
                to: Identity::new(Kind::Other, format!("{text} to")).unwrap(),
                keep: Keep::All,
                directives: vec![text.into()],
                expires: None,
                seal: false,
            },
            &context,
        )
        .unwrap();
        let context = Context { holder: Some(vec![Identity::new(Kind::Other, format!("{text} to")).unwrap()]), ..context };
        let result = verify(delegated.as_str(), &context);
        assert!(result.valid, "{text:?}: {result:?}");
        assert_eq!(result.label.as_deref(), Some(text));
        assert_eq!(result.subject, Some(request.subject.clone()));
        assert_eq!(result.grants, request.grants);
        let directives: Vec<&str> = result.directives.iter().map(|d| d.text.as_str()).collect();
        assert_eq!(directives, [text, text]);

        // Each block holds exactly the facts Kynes wrote and one check.
        let biscuit = Biscuit::from_base64(biscuit_part(delegated.as_str()), key.public()).unwrap();
        let blocks = datalog::read_blocks(&datalog::authorizer(&biscuit, NOW).unwrap()).unwrap();
        let names: Vec<Vec<&str>> = blocks.iter().map(|block| block.facts.iter().map(|fact| fact.name.as_str()).collect()).collect();
        assert_eq!(
            names,
            [
                vec!["kynes", "issuer", "label", "issued", "subject", "grant", "delegable", "directive", "expires"],
                vec!["delegation", "keep", "directive"],
            ],
            "{text:?}"
        );
        assert_eq!(blocks[0].checks.len(), 1);
        assert!(blocks[1].checks.is_empty());
        assert!(blocks.iter().all(|block| !block.foreign));

        // The preview, read back as Datalog, holds the same facts as the block.
        let preview = preview(&request, "alice", NOW).unwrap();
        let parsed = Biscuit::builder()
            .code(&preview)
            .and_then(|builder| builder.build(&key))
            .unwrap_or_else(|e| panic!("{text:?}: the preview is not Datalog: {e}\n{preview}"));
        let reparsed = datalog::read_blocks(&datalog::authorizer(&parsed, NOW).unwrap()).unwrap();
        assert_eq!(reparsed[0].facts, blocks[0].facts, "{text:?}");
        assert_eq!(reparsed[0].checks, blocks[0].checks, "{text:?}");
    }
}

/// Facts are read by the block that carries them, on a token whose blocks
/// hold facts of the same name.
#[test]
fn facts_are_read_by_block() {
    let key = PrivateKey::new();
    let keys = HashMap::from([("alice".to_owned(), key.public())]);
    let token = issue(&release_request(), "alice", &key, NOW).unwrap();
    let delegated = delegate(
        token.as_str(),
        &Delegation {
            to: id("t3-thread:helper"),
            keep: Keep::All,
            directives: vec!["From the lead.".into()],
            expires: Some(datetime!(2026-06-01 18:00 UTC)),
            seal: false,
        },
        &Context { now: NOW, keys: &keys, revoked: None, holder: Some(vec![id("t3-thread:lead")]), asked: vec![] },
    )
    .unwrap();
    let biscuit = Biscuit::from_base64(biscuit_part(delegated.as_str()), key.public()).unwrap();
    let blocks = datalog::read_blocks(&datalog::authorizer(&biscuit, NOW).unwrap()).unwrap();
    let named = |block: &RawBlock, name: &str| -> Vec<Vec<Value>> {
        block.facts.iter().filter(|fact| fact.name == name).map(|fact| fact.values.clone()).collect()
    };
    assert_eq!(blocks.len(), 2);
    assert_eq!(named(&blocks[0], "directive"), [vec![Value::Text("Do not force-push.".into())]]);
    assert_eq!(named(&blocks[1], "directive"), [vec![Value::Text("From the lead.".into())]]);
    assert_eq!(named(&blocks[0], "expires"), [vec![Value::Date(datetime!(2026-06-02 12:00 UTC))]]);
    assert_eq!(named(&blocks[1], "expires"), [vec![Value::Date(datetime!(2026-06-01 18:00 UTC))]]);
    assert_eq!(blocks[0].checks, [Some(datetime!(2026-06-02 12:00 UTC))]);
    assert_eq!(blocks[1].checks, [Some(datetime!(2026-06-01 18:00 UTC))]);
}

#[test]
fn a_request_that_does_not_conform_is_refused_with_its_field() {
    let key = PrivateKey::new();
    let refused = |change: &dyn Fn(&mut TokenRequest), operator: &str| {
        let mut request = release_request();
        change(&mut request);
        let error = issue(&request, operator, &key, NOW).unwrap_err();
        assert_eq!(preview(&request, operator, NOW).unwrap_err(), error);
        (error.field(), error)
    };
    let entry = |name: &str, value: &str| GrantEntry { grant: Grant::new(name, value), delegable: false };
    assert_eq!(refused(&|_| {}, "Alice").1, RequestError::Operator);
    assert_eq!(refused(&|r| r.label.clear(), "alice").0, "label");
    assert_eq!(refused(&|r| r.label = "é".repeat(LABEL_MAX + 1), "alice").1, RequestError::LabelTooLong);
    assert!(issue(&TokenRequest { label: "é".repeat(LABEL_MAX), ..release_request() }, "alice", &key, NOW).is_ok());
    assert_eq!(refused(&|r| r.grants.push(entry("-x", "v")), "alice").0, "grants[1].name");
    assert_eq!(refused(&|r| r.grants.push(entry("x", "")), "alice").0, "grants[1].value");
    assert_eq!(refused(&|r| r.grants.push(entry("operator", "alice")), "alice").1, RequestError::GrantNamedOperator(1));
    assert_eq!(refused(&|r| r.grants.push(entry("merge", "kynes")), "alice").1, RequestError::GrantRepeated(1));
    assert_eq!(refused(&|r| r.directives.push(String::new()), "alice").0, "directives[1]");
    assert_eq!(refused(&|r| r.expires = Some(NOW), "alice").0, "expires-at");
}

#[test]
fn a_grant_is_written_name_equals_value() {
    assert_eq!("merge=a=b".parse(), Ok(Grant::new("merge", "a=b")));
    assert_eq!("merge".parse::<Grant>(), Err(GrantError::NoValue));
    assert_eq!("Merge=x".parse::<Grant>(), Err(GrantError::BadName));
    assert_eq!("merge=".parse::<Grant>(), Err(GrantError::EmptyValue));
    assert_eq!(Grant::new("merge", "a=b").to_string(), "merge=a=b");
}

#[test]
fn an_issued_token_has_the_wire_form_and_its_revocation_identifier() {
    let key = PrivateKey::new();
    let token = issue(&release_request(), "alice", &key, NOW).unwrap();
    assert!(token.as_str().starts_with("kynes.alice."));
    assert!(!token.as_str().chars().any(char::is_whitespace));
    let ids = UnverifiedBiscuit::from_base64(biscuit_part(token.as_str())).unwrap().revocation_identifiers();
    assert_eq!(token.revocation_id(), hex(&ids[0]));
    assert_eq!(token.revocation_id().len(), 128);
    assert!(token.revocation_id().chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
}

#[test]
fn a_revoked_list_in_upper_case_still_revokes() {
    let key = PrivateKey::new();
    let keys = HashMap::from([("alice".to_owned(), key.public())]);
    let token = issue(&release_request(), "alice", &key, NOW).unwrap();
    let result = verify(
        token.as_str(),
        &Context {
            now: NOW,
            keys: &keys,
            revoked: Some(HashSet::from([token.revocation_id().to_ascii_uppercase()])),
            holder: None,
            asked: vec![],
        },
    );
    assert_eq!(result.reason, Some(Reason::Revoked));
}
