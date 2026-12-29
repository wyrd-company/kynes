//! `kynes enroll`: submits the selected SSH public key for an operator to approve, and with `--wait` stays until one does.

use std::cell::RefCell;
use std::time::Duration;

use clap::Args;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, sleep, timeout_at};

use super::agent::{AgentService, Answer};
use super::answers::{Defined, ServiceError};
use super::holder::{ClientArgs, Stop, usage};
use super::output::{say, show};
use crate::agent_auth::{CLIENT_NAME_RULE, is_client_name};

/// The pause between two looks at whether the key is approved.
const PAUSE: Duration = Duration::from_secs(2);

#[derive(Debug, Args)]
pub struct EnrollArgs {
    /// Propose this name for the client: 1 to 63 lower-case letters, digits, underscores and hyphens. An operator can choose another.
    #[arg(long, value_name = "NAME", value_parser = parse_label)]
    pub label: Option<String>,
    /// Wait until an operator approves or rejects the key.
    #[arg(long)]
    pub wait: bool,
    /// Stop waiting this long after the command started, such as 90s, 10m or 2h. Run the command again to go on. Needs --wait.
    #[arg(long, value_name = "DURATION", value_parser = super::pickup::parse_timeout, requires = "wait")]
    pub timeout: Option<Duration>,
    /// Print the enrollment as one JSON object.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub client: ClientArgs,
}

fn parse_label(text: &str) -> Result<String, String> {
    if is_client_name(text) { Ok(text.to_owned()) } else { Err(CLIENT_NAME_RULE.to_owned()) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Pending,
    Approved,
}

/// Where the key stands, as the service answers it.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Enrollment {
    id: String,
    fingerprint: String,
    status: Status,
    label: Option<String>,
}

/// The answer to a submission.
#[derive(Deserialize)]
#[serde(transparent)]
struct Submitted(Enrollment);

/// The answer to a look.
#[derive(Deserialize)]
#[serde(transparent)]
struct Found(Enrollment);

impl Defined for Submitted {
    const ENDPOINT: (&'static str, &'static str) = ("post", "/api/agent/enroll");
}

impl Defined for Found {
    const ENDPOINT: (&'static str, &'static str) = ("get", "/api/agent/enroll");
}

/// `kynes enroll`.
pub async fn run(args: EnrollArgs) -> u8 {
    let started = Instant::now();
    // What the service last said, which `--timeout` prints.
    let last = RefCell::new(None);
    let work = enroll(&args, &last);
    let ended = match args.timeout {
        None => work.await,
        Some(timeout) => match started.checked_add(timeout) {
            None => Err(usage("the duration given with --timeout is too long")),
            Some(at) => timeout_at(at, work).await.unwrap_or_else(|_| Err(timed_out(&args, last.borrow().as_ref()))),
        },
    };
    match ended {
        Ok(()) => 0,
        Err(Stop(code)) => code,
    }
}

fn timed_out(args: &EnrollArgs, last: Option<&Enrollment>) -> Stop {
    match last {
        Some(enrollment) => {
            if args.json {
                show!("{}", json!(enrollment));
            }
            say!("error: the time given with --timeout ended, and no operator has approved the key {} yet", enrollment.fingerprint);
            say!("The key stays enrolled: run `kynes enroll --wait` again to go on.");
            Stop(5)
        }
        None => {
            say!("error: the time given with --timeout ended before the service answered: run the command again");
            Stop(3)
        }
    }
}

async fn enroll(args: &EnrollArgs, last: &RefCell<Option<Enrollment>>) -> Result<(), Stop> {
    let service = AgentService::open(&args.client, None).await?;
    if service.is_certified() {
        return Err(usage(
            "ssh-identity selects a certificate, which is not enrolled: an operator trusts the CA that signed it. Put plain: in front of the \
             selector, or use file: in place of cert-file:, to enroll the key itself",
        ));
    }
    let mut body = Map::new();
    if let Some(label) = &args.label {
        body.insert("label".to_owned(), json!(label));
    }
    // An answer about another key says nothing about this one.
    let fingerprint = service.fingerprint();
    let mut enrollment = answered(service.post::<Submitted>(Value::Object(body).to_string()).await?, &fingerprint, |Submitted(it)| it)?;
    if enrollment.status == Status::Pending && args.wait {
        say!("The key {fingerprint} waits for an operator to approve it at {}", service.url());
        say!("The operator has to see the same fingerprint there.");
        while enrollment.status == Status::Pending {
            last.replace(Some(enrollment.clone()));
            sleep(PAUSE).await;
            let found = match service.get::<Found>().await? {
                Answer::Refused(ServiceError { code, .. }) if code == "not-found" => return Err(rejected(&fingerprint)),
                answer => answered(answer, &fingerprint, |Found(it)| it)?,
            };
            if found.id != enrollment.id {
                return Err(rejected(&fingerprint));
            }
            enrollment = found;
        }
    }
    if args.json {
        show!("{}", json!(enrollment));
        return Ok(());
    }
    show!("Fingerprint: {}", enrollment.fingerprint);
    show!("Status:      {}", if enrollment.status == Status::Approved { "approved" } else { "pending" });
    if let Some(label) = &enrollment.label {
        show!("Label:       {label}");
    }
    if enrollment.status == Status::Pending {
        say!("An operator approves it at {}, where the same fingerprint has to be shown.", service.url());
    }
    Ok(())
}

fn rejected(fingerprint: &str) -> Stop {
    say!("error: an operator rejected the key {fingerprint}: run `kynes enroll` again to submit it once more");
    Stop(1)
}

/// The enrollment that the service answered about the key with this fingerprint, or why there is none.
fn answered<T: DeserializeOwned>(
    answer: Answer<T>,
    fingerprint: &str,
    enrollment: impl FnOnce(T) -> Enrollment,
) -> Result<Enrollment, Stop> {
    match answer {
        Answer::Done(done) => {
            let enrollment = enrollment(done);
            if enrollment.fingerprint == fingerprint {
                return Ok(enrollment);
            }
            say!("error: the service answered about another key than the one that signed: check that service-url leads to Kynes");
            Err(Stop(3))
        }
        Answer::Refused(error) => {
            say!("error: the service does not enroll the key {fingerprint} ({}): {}", error.field.unwrap_or(error.code), error.message);
            Err(Stop(1))
        }
        Answer::None(reason) => {
            say!("error: {reason}");
            say!("Run `kynes enroll` again to check or submit the key.");
            Err(Stop(3))
        }
    }
}
