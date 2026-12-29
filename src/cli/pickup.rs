//! What the request commands and `kynes collect` share: a directory for each
//! request with the secret that collects its result, sending a submission
//! again, waiting for the decision, and collecting.
//!
//! The rules are in `docs/specifications/command-line.yml`, from `--wait` to
//! "Exit codes". Each step leaves the directory so that `kynes collect` can go
//! on from there, because the command can be stopped at any point.

use std::cell::{Cell, RefCell};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use clap::Args;
use reqwest::Url;
use ring::rand::SecureRandom;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, sleep, sleep_until, timeout_at};

use super::agent::{AgentService, Answer};
use super::answers::{Pickup, Receipt, ServiceError, Status};
use super::config::RecordedServiceModes;
use super::holder::{self, ClientArgs, Stop, usage};
use super::output::{say, show};
use super::{templates, voucher};
use crate::config::secret::SecretString;
use crate::server::terms::VOUCHER_PREFIX;

/// How long a service that does not answer is tried again.
const TRY_AGAIN_FOR: Duration = Duration::from_secs(5 * 60);

/// How long before the end of that the last attempt begins, so that it can
/// still be answered.
const LAST_ATTEMPT: Duration = Duration::from_secs(5);

/// The pause before the first of those attempts. It doubles after each one.
const SHORTEST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

/// How long the service is asked to hold a pickup open for a decision, which
/// is the longest it does.
const HOLD: Duration = Duration::from_secs(30);

/// Whether a command waits for the decision, and for how long.
#[derive(Debug, Args)]
pub struct WaitArgs {
    /// Wait until the request is decided, then collect the result.
    #[arg(long)]
    pub wait: bool,
    /// Stop waiting this long after the command started, such as 90s, 10m or 2h. `kynes collect` resumes. Needs --wait.
    #[arg(long, value_name = "DURATION", value_parser = parse_timeout, requires = "wait")]
    pub timeout: Option<Duration>,
}

pub(super) fn parse_timeout(text: &str) -> Result<Duration, String> {
    holder::parse_duration(text, "a duration")
}

#[derive(Debug, Args)]
pub struct CollectArgs {
    /// The request's id, as `kynes request` printed it.
    #[arg(value_name = "REQUEST_ID")]
    pub id: RequestId,
    #[command(flatten)]
    pub wait: WaitArgs,
    /// Print the outcome as one JSON object.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub agent: ClientArgs<RecordedServiceModes>,
}

/// A request's id: the first 32 characters of the SHA-256 of its pickup
/// secret, in lower-case hexadecimal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct RequestId(String);

impl RequestId {
    const LENGTH: usize = 32;
}

impl FromStr for RequestId {
    type Err = String;

    fn from_str(text: &str) -> Result<RequestId, String> {
        if text.len() == RequestId::LENGTH && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(RequestId(text.to_owned()))
        } else {
            Err(format!("a request id is {} lower-case hexadecimal digits, as `kynes request` prints it", RequestId::LENGTH))
        }
    }
}

impl TryFrom<String> for RequestId {
    type Error = String;

    fn try_from(text: String) -> Result<RequestId, String> {
        text.parse()
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a command knows about its request, as `--json` prints it. The creation
/// time and the review URL are there for a request command alone.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct Outcome {
    id: RequestId,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voucher_file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    voucher: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<Value>,
}

// The state directory.

/// The directory of one request, which holds all that `kynes collect` needs.
struct Saved {
    id: RequestId,
    dir: PathBuf,
}

/// The text whose hash the request was submitted with.
const PICKUP_SECRET: &str = "pickup-secret";
/// The URL of the service it was sent to.
const SERVICE_URL: &str = "service-url";
/// The submission's body, until the service says whether it is stored.
const SUBMISSION: &str = "submission.json";
/// The service's answer that it is, which alone holds the review URL.
const RECEIPT: &str = "receipt.json";
/// The collected token.
const TOKEN: &str = "token";
const ORIGINAL_VOUCHER: &str = "voucher-original";
const VOUCHER: &str = "voucher";
/// A template proposal or voucher request keeps its kind independently of the submission and receipt.
const REQUEST_KIND: &str = "kind";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum RequestKind {
    #[default]
    Token,
    Voucher,
    Template,
}

impl RequestKind {
    fn matches_pickup(self, answer: &Pickup) -> bool {
        match answer.status {
            Status::Approved => match self {
                Self::Token => answer.token.is_some(),
                Self::Voucher => answer.voucher.is_some(),
                Self::Template => answer.token.is_none() && answer.voucher.is_none(),
            },
            Status::Interrupted | Status::Revoked => self == Self::Token,
            Status::Expired => self != Self::Template,
            Status::Cancelled => self == Self::Voucher,
            Status::Pending | Status::Denied => true,
        }
    }
}

impl Saved {
    /// The directory for `id`: `requests/<id>` under `$XDG_STATE_HOME/kynes`,
    /// or under `~/.local/state/kynes` when that is unset, empty or relative.
    fn locate(id: RequestId) -> Result<Saved, Stop> {
        let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let state = variable("XDG_STATE_HOME")
            .filter(|path| path.is_absolute())
            .or_else(|| variable("HOME").map(|home| home.join(".local/state")))
            .ok_or_else(|| usage("there is no place to keep the request's pickup secret: set HOME or XDG_STATE_HOME"))?;
        Ok(Saved { dir: state.join("kynes/requests").join(&id.0), id })
    }

    /// Creates the directory with the submission that is about to be sent. The
    /// secret comes last, so that what a stopped command leaves half made is
    /// not taken for a request that was sent.
    fn create(
        &self,
        pickup_secret: &SecretString,
        service: &Url,
        body: &str,
        kind: RequestKind,
        voucher: Option<&SecretString>,
    ) -> Result<(), Stop> {
        private_directory(self.dir.parent().unwrap_or(&self.dir), true)
            .and_then(|()| private_directory(&self.dir, false))
            .map_err(|error| self.unusable(&error))?;
        let written = (|| {
            self.write(SUBMISSION, body)?;
            self.write(SERVICE_URL, service.as_str())?;
            match kind {
                RequestKind::Token => {}
                RequestKind::Voucher => self.write(REQUEST_KIND, "voucher")?,
                RequestKind::Template => self.write(REQUEST_KIND, "template")?,
            }
            if let Some(voucher) = voucher {
                self.write(ORIGINAL_VOUCHER, voucher.expose())?;
            }
            self.write(PICKUP_SECRET, pickup_secret.expose())
        })();
        written.map_err(|error| {
            self.remove();
            self.unusable(&error)
        })
    }

    /// The pickup secret, and the URL of the service the request was sent to.
    fn read(&self) -> Result<(SecretString, Url), Stop> {
        if !self.dir.is_dir() {
            return Err(usage(format_args!(
                "there is no request {} in {}: it was sent from another machine or user, or it ended without a result, which removes it",
                self.id,
                self.dir.parent().unwrap_or(&self.dir).display()
            )));
        }
        let read = |name: &str| fs::read_to_string(self.dir.join(name)).map_err(|error| self.unusable(&format_args!("{name}: {error}")));
        let url = read(SERVICE_URL)?.parse().map_err(|error| self.unusable(&format_args!("{SERVICE_URL}: {error}")))?;
        Ok((SecretString::new(read(PICKUP_SECRET)?), url))
    }

    fn kind(&self) -> Result<Option<RequestKind>, Stop> {
        match fs::read_to_string(self.dir.join(REQUEST_KIND)) {
            Ok(kind) => Ok(match kind.as_str() {
                "voucher" => Some(RequestKind::Voucher),
                "template" => Some(RequestKind::Template),
                _ => None,
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(self.unusable(&error)),
        }
    }

    /// The body of a submission that may not have reached the service. It holds the voucher that the request presents.
    fn submission(&self) -> Result<Option<String>, Stop> {
        match fs::read_to_string(self.dir.join(SUBMISSION)) {
            Ok(body) => Ok(Some(body)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(self.unusable(&format_args!("{SUBMISSION}: {error}"))),
        }
    }

    /// Keeps the service's answer that the request is stored, and then deletes
    /// the body. While there is no receipt the body stays, because sending it
    /// again is the only other way to the review URL. What the body alone said
    /// about the request is kept with the answer.
    fn submitted(&self, receipt: Receipt, presents_voucher: bool, kind: RequestKind) {
        match self.write(RECEIPT, &json!(Submitted { receipt, presents_voucher, kind }).to_string()) {
            Ok(()) => warn_unless_removed(&self.dir.join(SUBMISSION), |path| fs::remove_file(path)),
            Err(error) => say!("warning: cannot keep the service's answer in {}: {error}", self.dir.display()),
        }
    }

    /// The service's answer that the request is stored, once there is one.
    fn receipt(&self) -> Option<Submitted> {
        serde_json::from_str(&fs::read_to_string(self.dir.join(RECEIPT)).ok()?).ok()
    }

    /// Writes the token to its file, and returns the file's path.
    fn keep_token(&self, token: &str) -> Result<PathBuf, Stop> {
        self.write(TOKEN, &format!("{token}\n")).map_err(|error| self.unusable(&error))?;
        Ok(self.dir.join(TOKEN))
    }

    fn keep_voucher(&self) -> Result<PathBuf, Stop> {
        let text = fs::read_to_string(self.dir.join(ORIGINAL_VOUCHER))
            .map_err(|error| self.unusable(&format_args!("the original voucher could not be read: {error}")))?;
        if voucher::secret_of(&text).is_none() {
            return Err(self.unusable(&"the original voucher is invalid"));
        }
        self.write(VOUCHER, &format!("{text}\n")).map_err(|error| self.unusable(&error))?;
        Ok(self.dir.join(VOUCHER))
    }

    /// Removes the directory of a request that has no result to collect.
    fn remove(&self) {
        warn_unless_removed(&self.dir, |path| fs::remove_dir_all(path));
    }

    /// Writes a file whole or not at all, so that whoever reads it never finds
    /// half a token.
    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        let staged = self.dir.join(format!(".{name}.{}", std::process::id()));
        let written = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&staged)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| fs::rename(&staged, self.dir.join(name)));
        if written.is_err() {
            warn_unless_removed(&staged, |path| fs::remove_file(path));
        }
        written
    }

    fn unusable(&self, error: &dyn std::fmt::Display) -> Stop {
        usage(format_args!("the state directory {} of the request cannot be used: {error}", self.dir.display()))
    }
}

/// What is kept of a submission once the service has answered that it is
/// stored.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Submitted {
    #[serde(flatten)]
    receipt: Receipt,
    /// Whether the request presented a voucher, which says why it has no token
    /// when it has none.
    #[serde(default)]
    presents_voucher: bool,
    #[serde(default)]
    kind: RequestKind,
}

/// Creates a directory that only its owner can use, with those above it when
/// `with_parents` says so.
fn private_directory(path: &Path, with_parents: bool) -> io::Result<()> {
    DirBuilder::new().recursive(with_parents).mode(0o700).create(path)
}

/// Another command for the same request may have removed it already.
fn warn_unless_removed(path: &Path, remove: impl Fn(&Path) -> io::Result<()>) {
    if let Err(error) = remove(path)
        && !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
    {
        say!("warning: cannot remove {}: {error}", path.display());
    }
}

/// A new pickup secret, 32 random bytes in URL-safe base64 without padding,
/// with its SHA-256 and the id that makes.
fn new_pickup_secret() -> Result<(SecretString, String, RequestId), Stop> {
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| usage("the system's random number generator failed"))?;
    let secret = URL_SAFE_NO_PAD.encode(bytes);
    let digest = ring::digest::digest(&ring::digest::SHA256, secret.as_bytes());
    let hash: String = digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    let id = RequestId(hash[..RequestId::LENGTH].to_owned());
    Ok((SecretString::new(secret), hash, id))
}

// Following a request.

/// The last attempt to reach the service that completed, by which alone
/// `--timeout` chooses the exit code.
#[derive(Default)]
enum Last {
    #[default]
    NoAttempt,
    NotAnswered(String),
    Answered(Outcome),
}

/// One command that follows one request to its end.
struct Follow {
    /// Whether it is `kynes collect`, and not the command that submits.
    collects: bool,
    wait: bool,
    json: bool,
    ends_at: Option<Instant>,
    /// The request, once `kynes collect` can resume it.
    resumable: RefCell<Option<RequestId>>,
    last: RefCell<Last>,
    /// Whether the request presents a voucher, which decides it at once.
    presents_voucher: Cell<bool>,
    /// Whether it has said that the request is undecided, and where an
    /// operator reviews it.
    said_undecided: Cell<bool>,
}

/// Submits a request of `kind` with what `content` comes to, and follows it as
/// `wait` says. The time that `--timeout` gives starts before `content` does.
/// Returns the exit code.
pub(super) async fn submit(
    kind: RequestKind,
    content: impl Future<Output = Result<Map<String, Value>, Stop>>,
    agent: &ClientArgs,
    wait: &WaitArgs,
    json: bool,
) -> u8 {
    match Follow::new(false, wait, json) {
        Ok(follow) => {
            follow
                .to_the_end(async {
                    let content = content.await?;
                    check_voucher_text(&content)?;
                    let service = AgentService::open(agent, None).await?;
                    follow.submit(kind, content, service).await
                })
                .await
        }
        Err(Stop(code)) => code,
    }
}

/// Prepares the submission within the command's deadline, using one service.
pub(super) async fn submit_prepared(
    kind: RequestKind,
    agent: &ClientArgs,
    wait: &WaitArgs,
    json: bool,
    prepare: impl AsyncFnOnce(&AgentService) -> Result<Map<String, Value>, Stop>,
) -> u8 {
    match Follow::new(false, wait, json) {
        Ok(follow) => {
            follow
                .to_the_end(async {
                    let prepared = async {
                        let service = AgentService::open(agent, None).await?;
                        let content = prepare(&service).await?;
                        check_voucher_text(&content)?;
                        Ok((service, content))
                    };
                    let (service, content) = prepared.await.inspect_err(|Stop(code)| {
                        if *code == 3 {
                            say!("Nothing was sent or stored: run the command again.");
                        }
                    })?;
                    follow.submit(kind, content, service).await
                })
                .await
        }
        Err(Stop(code)) => code,
    }
}

fn check_voucher_text(content: &Map<String, Value>) -> Result<(), Stop> {
    // No argument holds one, but the variables that name the subject may.
    if let Some((field, _)) = content.iter().find(|(name, field)| *name != "voucher" && voucher::is_in(field)) {
        return Err(usage(format_args!(
            "the request's {field} would hold the text of a voucher, which whoever reads the request could use"
        )));
    }
    Ok(())
}

/// `kynes collect`.
pub async fn collect(args: CollectArgs) -> u8 {
    match Follow::new(true, &args.wait, args.json) {
        Ok(follow) => follow.to_the_end(follow.collect(&args)).await,
        Err(Stop(code)) => code,
    }
}

impl Follow {
    fn new(collects: bool, wait: &WaitArgs, json: bool) -> Result<Follow, Stop> {
        let ends_at = match wait.timeout {
            Some(timeout) => {
                Some(Instant::now().checked_add(timeout).ok_or_else(|| usage("the duration given with --timeout is too long"))?)
            }
            None => None,
        };
        Ok(Follow {
            collects,
            wait: wait.wait,
            json,
            ends_at,
            resumable: RefCell::default(),
            last: RefCell::default(),
            presents_voucher: Cell::default(),
            said_undecided: Cell::default(),
        })
    }

    /// Runs `work` until it ends or `--timeout` ends it, wherever it is.
    async fn to_the_end(&self, work: impl Future<Output = Result<u8, Stop>>) -> u8 {
        let ended = match self.ends_at {
            Some(at) => timeout_at(at, work).await.unwrap_or_else(|_| Ok(self.timed_out())),
            None => work.await,
        };
        match ended {
            Ok(code) | Err(Stop(code)) => code,
        }
    }

    fn timed_out(&self) -> u8 {
        let ended = "the time given with --timeout ended";
        if self.resumable.borrow().is_none() {
            say!("error: {ended} before anything was sent, and nothing is stored: run the command again");
            return 3;
        }
        let code = match &*self.last.borrow() {
            Last::Answered(outcome) => {
                self.print_json(outcome);
                let standing = if outcome.status == Status::Approved { "is approved and not collected yet" } else { "is not decided yet" };
                say!("error: {ended}, and the request {standing}");
                5
            }
            Last::NotAnswered(reason) => {
                say!("error: {ended}, and the last attempt failed: {reason}");
                3
            }
            Last::NoAttempt => {
                say!("error: {ended} before the service answered");
                3
            }
        };
        self.say_how_to_resume();
        code
    }

    fn say_how_to_resume(&self) {
        if let Some(id) = &*self.resumable.borrow() {
            say!("`kynes collect {id} --wait` goes on from here.");
        }
    }

    /// Says that the request is undecided, with the review URL, which whoever
    /// runs the command has to pass on to an operator.
    fn say_undecided(&self, outcome: &Outcome) {
        if outcome.status != Status::Pending || self.said_undecided.replace(true) {
            return;
        }
        match &outcome.review_url {
            Some(url) => say!("The request {} is stored and not decided yet. An operator reviews it at {url}", outcome.id),
            None => say!("The request {} is not decided yet.", outcome.id),
        }
    }

    async fn submit(&self, kind: RequestKind, mut content: Map<String, Value>, service: AgentService) -> Result<u8, Stop> {
        let (pickup_secret, pickup_hash, id) = new_pickup_secret()?;
        let original = if kind == RequestKind::Voucher {
            let mut bytes = [0u8; 32];
            ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| usage("the system's random number generator failed"))?;
            let text = format!("{VOUCHER_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
            let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
            let hash: String = digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
            content.insert("voucher-hash".to_owned(), json!(hash));
            Some(SecretString::new(text))
        } else {
            None
        };
        content.insert("kind".to_owned(), json!(kind));
        content.insert("pickup-hash".to_owned(), json!(pickup_hash));
        let body = Value::Object(content).to_string();
        let saved = Saved::locate(id)?;
        saved.create(&pickup_secret, service.url(), &body, kind, original.as_ref())?;
        // From here on the request can be resumed, so the id is printed before anything is sent.
        say!("Request {id}: `kynes collect {id}` collects the result, and resumes this command if it stops.", id = saved.id);
        self.resumable.replace(Some(saved.id.clone()));
        let service = self.about(service, &pickup_secret, Some(&body), original.as_ref().map(SecretString::expose));

        let outcome = self.send(&service, &saved, body, kind).await?;
        if let Some(why) = self.why_no_result(outcome.status, kind) {
            return Ok(self.no_result(&saved, &outcome, why));
        }
        if self.wait || self.presents_voucher.get() {
            return self.pick_up(&service, &saved, &pickup_secret, outcome, kind).await;
        }
        let title = match kind {
            RequestKind::Token => "Token request submitted.",
            RequestKind::Voucher => "Voucher request submitted.",
            RequestKind::Template => "Template proposal submitted.",
        };
        self.print(title, &outcome);
        Ok(0)
    }

    async fn collect(&self, args: &CollectArgs) -> Result<u8, Stop> {
        let saved = Saved::locate(args.id.clone())?;
        let (pickup_secret, url) = saved.read()?;
        self.resumable.replace(Some(args.id.clone()));
        let service = AgentService::open(&args.agent, Some(&url)).await?;
        let submission = saved.submission()?;
        let mut outcome = Outcome {
            id: args.id.clone(),
            status: Status::Pending,
            created_at: None,
            review_url: None,
            token_file: None,
            voucher_file: None,
            voucher: None,
            template: None,
        };
        let receipt = saved.receipt();
        let from_submission = submission
            .as_deref()
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .and_then(|body| serde_json::from_value(body["kind"].clone()).ok());
        let kind = saved.kind()?.or(from_submission).or_else(|| receipt.as_ref().map(|saved| saved.kind)).unwrap_or_default();
        let original = if kind == RequestKind::Voucher { fs::read_to_string(saved.dir.join(ORIGINAL_VOUCHER)).ok() } else { None };
        let service = self.about(service, &pickup_secret, submission.as_deref(), original.as_deref());

        if let Some(Submitted { receipt, presents_voucher, .. }) = receipt {
            outcome.review_url = Some(receipt.review_url);
            self.presents_voucher.set(presents_voucher || self.presents_voucher.get());
        }
        if let Some(body) = submission {
            outcome = self.send(&service, &saved, body, kind).await?;
            if let Some(why) = self.why_no_result(outcome.status, kind) {
                return Ok(self.no_result(&saved, &outcome, why));
            }
        }
        self.pick_up(&service, &saved, &pickup_secret, outcome, kind).await
    }

    /// Protects the pickup secret and the voucher the request presents or will collect from service output.
    fn about(&self, service: AgentService, pickup_secret: &SecretString, submission: Option<&str>, original: Option<&str>) -> AgentService {
        let submission: Value = submission.and_then(|body| serde_json::from_str(body).ok()).unwrap_or_default();
        let presentation = submission["voucher"].as_str().and_then(voucher::secret_of);
        self.presents_voucher.set(presentation.is_some());
        let vouchers = [presentation, original.and_then(voucher::secret_of)].into_iter().flatten();
        service.about([pickup_secret.clone()].into_iter().chain(vouchers.map(|secret| SecretString::new(secret.to_owned()))).collect())
    }

    /// Why there is no token and never will be when the request stands so, or
    /// `None` when there is one or may be one later.
    fn why_no_result(&self, status: Status, kind: RequestKind) -> Option<&'static str> {
        if kind == RequestKind::Template && status == Status::Denied {
            return Some("an operator denied the template proposal");
        }
        if kind == RequestKind::Voucher {
            return match status {
                Status::Denied => Some("an operator denied the request, so there is no voucher"),
                Status::Expired => Some("the voucher has expired: submit a new request if it is still needed"),
                Status::Cancelled => Some("the operator cancelled the voucher"),
                _ => None,
            };
        }
        match status {
            Status::Denied if self.presents_voucher.get() => {
                Some("the operator cancelled the voucher while the token was being signed, so there is no token")
            }
            Status::Interrupted if self.presents_voucher.get() => Some(
                "the service stopped while it was signing the token, so there is none, and one use of the voucher is spent: submit a new \
                 request",
            ),
            _ => status.why_no_token(),
        }
    }

    /// Sends the saved submission until the service answers whether it is
    /// stored. The same body never makes a second request.
    async fn send(&self, service: &AgentService, saved: &Saved, body: String, kind: RequestKind) -> Result<Outcome, Stop> {
        let attempt = async |_| match service.call::<Receipt>(&saved.id, body.clone(), Duration::ZERO).await? {
            Answer::Done(receipt) if kind != RequestKind::Token && receipt.status == Status::Interrupted => {
                Ok(Answer::None("the service answered, but not as Kynes does for this kind of request".to_owned()))
            }
            answer => Ok(answer),
        };
        let answer = self.answered(attempt, |receipt: Receipt| {
            let outcome = Outcome {
                id: receipt.id.clone(),
                status: receipt.status,
                created_at: Some(receipt.created_at.clone()),
                review_url: Some(receipt.review_url.clone()),
                token_file: None,
                voucher_file: None,
                voucher: None,
                template: None,
            };
            saved.submitted(receipt, self.presents_voucher.get(), kind);
            outcome
        });
        match answer.await? {
            Ok(outcome) => {
                // The command that only submits prints it as its result.
                if self.wait || self.collects {
                    self.say_undecided(&outcome);
                }
                Ok(outcome)
            }
            Err(ServiceError { code, message, field }) => {
                let about = field.filter(|field| !field.is_empty()).unwrap_or(code);
                let what = match kind {
                    RequestKind::Token => "token request",
                    RequestKind::Voucher => "voucher request",
                    RequestKind::Template => "template proposal",
                };
                say!("error: {what} rejected ({about}): {message}");
                // Only now, so that a command that is stopped before it has said so can be run again and say it.
                saved.remove();
                Err(Stop(1))
            }
        }
    }

    /// Collects the result of `known`, once or, when the command waits, as
    /// soon as the request is decided.
    async fn pick_up(
        &self,
        service: &AgentService,
        saved: &Saved,
        pickup_secret: &SecretString,
        known: Outcome,
        kind: RequestKind,
    ) -> Result<u8, Stop> {
        let mut hold = Duration::ZERO;
        loop {
            let asked = Instant::now();
            let mut token = None;
            let mut voucher = None;
            let mut template = None;
            let attempt = async |again: bool| {
                // The first time, and after no answer, it is not held open, so that it says at once whether the service answers.
                let hold = if again { Duration::ZERO } else { hold };
                let body = json!({ "pickup-secret": pickup_secret.expose(), "wait-seconds": hold.as_secs() }).to_string();
                match service.call::<Pickup>(&saved.id, body, hold).await? {
                    Answer::Done(answer) if !kind.matches_pickup(&answer) => {
                        Ok(Answer::None("the service answered, but not as Kynes does for this kind of request".to_owned()))
                    }
                    answer => Ok(answer),
                }
            };
            let answer = self.answered(attempt, |pickup| {
                token = pickup.token;
                voucher = pickup.voucher;
                template = pickup.template;
                Outcome { status: pickup.status, ..known.clone() }
            });
            let outcome = answer.await?.map_err(|ServiceError { code, message, .. }| {
                say!("error: the service at {} does not hand over the result of the request {}: {message}", service.url(), saved.id);
                if code == "not-found" {
                    say!("It does not hold this request. It may be another service, or its database was replaced.");
                }
                say!("The request's directory {} is kept: try again when that is settled, or submit a new request.", saved.dir.display());
                Stop(1)
            })?;
            if let Some(token) = token {
                let outcome = Outcome { token_file: Some(saved.keep_token(&token)?), ..outcome };
                self.print("Token collected.", &outcome);
                return Ok(0);
            }
            if let Some(voucher) = voucher {
                let outcome = Outcome { voucher_file: Some(saved.keep_voucher()?), voucher: Some(voucher), ..outcome };
                self.print("Voucher collected.", &outcome);
                return Ok(0);
            }
            if kind == RequestKind::Template && outcome.status == Status::Approved {
                let outcome = Outcome { template: Some(template.unwrap_or(Value::Null)), ..outcome };
                self.print("Template proposal approved.", &outcome);
                return Ok(0);
            }
            if let Some(why) = self.why_no_result(outcome.status, kind) {
                return Ok(self.no_result(saved, &outcome, why));
            }
            self.say_undecided(&outcome);
            if !self.wait {
                self.print_json(&outcome);
                self.say_how_to_resume();
                return Ok(5);
            }
            if hold > Duration::ZERO && asked.elapsed() < SHORTEST_PAUSE {
                // It did not hold the request, as a service that is stopping does not.
                sleep(SHORTEST_PAUSE).await;
            }
            hold = HOLD;
        }
    }

    /// Makes an attempt until the service answers, and returns the outcome
    /// that `known` makes of the answer, or the service's refusal. When the
    /// command waits or submits, a service that does not answer is tried again
    /// until [`TRY_AGAIN_FOR`] after the first attempt it did not answer began,
    /// and an attempt that is under way then ends with it. `attempt` is told
    /// whether the last one was not answered.
    async fn answered<T>(
        &self,
        mut attempt: impl AsyncFnMut(bool) -> Result<Answer<T>, Stop>,
        known: impl FnOnce(T) -> Outcome,
    ) -> Result<Result<Outcome, ServiceError>, Stop> {
        // Why the last attempt was not answered, and when trying again ends.
        let mut unanswered: Option<(String, Instant)> = None;
        let mut pause = SHORTEST_PAUSE;
        loop {
            let began = Instant::now();
            let answer = match &unanswered {
                None => attempt(false).await,
                Some((reason, end)) => match timeout_at(*end, attempt(true)).await {
                    Ok(answer) => answer,
                    Err(_) => return Err(self.give_up(reason)),
                },
            };
            let reason = match answer.inspect_err(|_| self.say_how_to_resume())? {
                Answer::Done(done) => {
                    let outcome = known(done);
                    self.last.replace(Last::Answered(outcome.clone()));
                    return Ok(Ok(outcome));
                }
                Answer::Refused(refusal) => return Ok(Err(refusal)),
                Answer::None(reason) => reason,
            };
            let end = unanswered.map_or(began + TRY_AGAIN_FOR, |(_, end)| end);
            let last_attempt = end - LAST_ATTEMPT;
            if (self.collects && !self.wait) || Instant::now() >= last_attempt {
                return Err(self.give_up(&reason));
            }
            if pause == SHORTEST_PAUSE * 2 {
                // Not after the first one: a proxy that ends a long wait is no news.
                say!("Trying again for up to {} minutes: {reason}", TRY_AGAIN_FOR.as_secs() / 60);
            }
            self.last.replace(Last::NotAnswered(reason.clone()));
            unanswered = Some((reason, end));
            sleep_until((Instant::now() + pause).min(last_attempt)).await;
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// Ends a command whose service does not answer, for `reason`.
    fn give_up(&self, reason: &str) -> Stop {
        say!("error: {reason}");
        self.say_how_to_resume();
        Stop(3)
    }

    /// Ends the command for a request that yields no token, for the reason
    /// `why`.
    fn no_result(&self, saved: &Saved, outcome: &Outcome, why: &str) -> u8 {
        self.print_json(outcome);
        say!("error: {why}");
        // Only now, so that a command that is stopped before it has said so can be run again and say it.
        saved.remove();
        1
    }

    /// Prints what the command came to, after `title`, or as JSON.
    fn print(&self, title: &str, outcome: &Outcome) {
        if self.json {
            return self.print_json(outcome);
        }
        show!("{title}");
        show!("Id:         {}", outcome.id);
        show!("Status:     {}", json!(outcome.status).as_str().unwrap_or_default());
        if let Some(review_url) = outcome.review_url.as_ref().filter(|_| !self.collects) {
            show!("Review URL: {review_url}");
        }
        if let Some(token_file) = &outcome.token_file {
            show!("Token file: {}", token_file.display());
        }
        if let (Some(path), Some(voucher)) = (&outcome.voucher_file, &outcome.voucher) {
            show!("Voucher file: {}", path.display());
            show!("Approved by {}", voucher["operator"].as_str().expect("the operator was checked"));
            templates::print_terms(voucher);
            let limits = &voucher["limits"];
            match limits["max-tokens"].as_i64() {
                Some(max) => show!("  Tokens used: {} of {max}", voucher["tokens-used"]),
                None => show!("  Tokens used: {} (no count limit)", voucher["tokens-used"]),
            }
            if let Some(duration) = limits["valid-for-seconds"].as_u64() {
                show!("  Voucher valid for {} from approval", templates::duration(duration));
            }
            match limits["expires-at"].as_str() {
                Some(until) => show!("  Voucher expires: {until}"),
                None => show!("  Voucher has no time limit."),
            }
        }
        if let Some(template) = &outcome.template {
            if template.is_null() {
                show!("Approved as a personal template.");
            } else {
                super::templates::print_template(template);
                show!("A template grants nothing. Its directives bind nobody until a signed token states them.");
            }
        }
    }

    /// Prints `outcome` when `--json` asks for it.
    fn print_json(&self, outcome: &Outcome) {
        if self.json {
            let mut outcome = outcome.clone();
            if self.collects {
                (outcome.created_at, outcome.review_url) = (None, None);
            }
            show!("{}", serde_json::to_string(&outcome).expect("an outcome serializes"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn follow(collects: bool, wait: bool, timeout: Option<Duration>) -> Follow {
        let follow = Follow::new(collects, &WaitArgs { wait, timeout }, false).unwrap_or_else(|Stop(code)| panic!("{code}"));
        follow.resumable.replace(Some(id()));
        follow
    }

    fn id() -> RequestId {
        "0123456789abcdef0123456789abcdef".parse().unwrap()
    }

    fn pending(_: ()) -> Outcome {
        Outcome {
            id: id(),
            status: Status::Pending,
            created_at: None,
            review_url: None,
            token_file: None,
            voucher_file: None,
            voucher: None,
            template: None,
        }
    }

    /// Follows a service that takes `each` for each attempt and answers none
    /// before `answers_at`. Returns the exit code, or `None` when it was
    /// answered, with when each attempt began.
    async fn try_again(follow: &Follow, each: Duration, answers_at: Duration) -> (Option<u8>, Vec<Duration>) {
        let start = Instant::now();
        let mut began = Vec::new();
        let attempt = async |_| {
            began.push(start.elapsed());
            sleep(each).await;
            Ok(if start.elapsed() >= answers_at { Answer::Done(()) } else { Answer::None("nobody answered".to_owned()) })
        };
        let ended = follow.answered(attempt, pending).await.err().map(|Stop(code)| code);
        (ended, began)
    }

    #[tokio::test(start_paused = true)]
    async fn a_service_that_does_not_answer_is_tried_again_for_five_minutes_and_no_longer() {
        let (never, seconds) = (Duration::MAX, Duration::from_secs);
        for follow in [follow(false, false, None), follow(false, true, None), follow(true, true, None)] {
            // One that says no at once: the last attempt begins five seconds before the end.
            let start = Instant::now();
            let (code, began) = try_again(&follow, Duration::ZERO, never).await;
            assert_eq!((code, start.elapsed()), (Some(3), seconds(295)));
            assert_eq!((began.first(), began.last()), (Some(&Duration::ZERO), Some(&seconds(295))));
            let pauses: Vec<u64> = began.windows(2).map(|pair| (pair[1] - pair[0]).as_secs()).collect();
            assert_eq!(pauses[..5], [1, 2, 4, 8, 15]);
            assert!(pauses[5..].iter().all(|pause| (1..=15).contains(pause)), "{pauses:?}");

            // One that takes its time to fail, and one that never does: the attempt that is under way at the end ends then.
            for each in [seconds(3), seconds(10), seconds(40)] {
                let start = Instant::now();
                let (code, began) = try_again(&follow, each, never).await;
                assert_eq!(code, Some(3));
                assert!((seconds(295)..=seconds(300)).contains(&start.elapsed()), "{each:?}: {:?}", start.elapsed());
                assert!(began.last().unwrap() <= &seconds(295), "{each:?}: {began:?}");
            }

            // One that answers just in time is in time, and each wait for an answer has five minutes of its own.
            for _ in 0..2 {
                assert_eq!(try_again(&follow, Duration::ZERO, seconds(294)).await.0, None);
                assert_eq!(try_again(&follow, seconds(4), seconds(298)).await.0, None);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_attempt_that_never_ends_ends_with_the_five_minutes() {
        let follow = follow(false, true, None);
        let start = Instant::now();
        let attempt = async |again: bool| {
            if again {
                std::future::pending::<()>().await;
            }
            Ok(Answer::<()>::None("nobody answered".to_owned()))
        };
        let ended = follow.answered(attempt, pending).await.err().map(|Stop(code)| code);
        assert_eq!((ended, start.elapsed()), (Some(3), TRY_AGAIN_FOR));
    }

    #[tokio::test(start_paused = true)]
    async fn collect_without_wait_makes_one_attempt() {
        let (code, began) = try_again(&follow(true, false, None), Duration::ZERO, Duration::MAX).await;
        assert_eq!((code, began), (Some(3), vec![Duration::ZERO]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_timeout_longer_than_the_attempts_leaves_the_exit_code_to_them() {
        let minutes = |count: u64| Some(Duration::from_secs(count * 60));
        for (timeout, ended_after) in [(minutes(6), 295), (minutes(4), 240)] {
            let follow = follow(false, true, timeout);
            let start = Instant::now();
            let attempts = try_again(&follow, Duration::ZERO, Duration::MAX);
            let code = follow.to_the_end(async { Ok(attempts.await.0.unwrap()) }).await;
            assert_eq!((code, start.elapsed().as_secs()), (3, ended_after));
        }
    }

    #[test]
    fn an_id_is_the_start_of_the_hash_of_a_new_secret() {
        let (Ok((secret, hash, id)), Ok((other, ..))) = (new_pickup_secret(), new_pickup_secret()) else { panic!("no secret was made") };
        assert_eq!(URL_SAFE_NO_PAD.decode(secret.expose()).unwrap().len(), 32);
        assert_ne!(secret.expose(), other.expose());
        assert_eq!((hash.len(), id.to_string()), (64, hash[..32].to_owned()));
        for bad in [
            "",
            "0123456789abcdef0123456789abcde",
            "0123456789ABCDEF0123456789ABCDEF",
            "../../../../../../etc/passwd/x/yz",
            "kynes.alice.x",
        ] {
            assert!(bad.parse::<RequestId>().is_err(), "{bad:?}");
        }
    }
}
