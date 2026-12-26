//! The token specification: the domain types, building the authority block, appending a delegation, and verification.
//!
//! `docs/specifications/token.yml` is the contract this module implements.
//! Callers use [`issue`], [`delegate`] and [`verify`], and [`preview`] to show
//! an operator the authority block before it is signed. The module reads no
//! clock, environment, file or network: the time, the public keys, the revoked
//! list and the holder's identities come in through [`Context`].
//!
//! The wire form, the fact names and the Datalog live only here, and only
//! [`datalog`] touches Biscuit's Datalog.

mod datalog;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::str::FromStr;

use biscuit_auth::{Biscuit, UnverifiedBiscuit};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use self::datalog::{BlockContent, RawBlock, RawFact, Value};
pub use crate::identity::{Identity, Kind};
/// An operator's private key, which signs the authority block.
pub use biscuit_auth::PrivateKey;
/// An operator's public key, written `ed25519/<hex>`.
pub use biscuit_auth::PublicKey;

/// The format version this module writes and reads.
const VERSION: i64 = 1;

/// The longest label a token request may carry, in characters.
pub const LABEL_MAX: usize = 200;

/// The name of the grant that carries the operator choice.
pub const OPERATOR_GRANT: &str = "operator";

/// A named authority with a value. Two grants are the same grant when their
/// names and values are equal character for character.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Grant {
    pub name: String,
    pub value: String,
}

impl Grant {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Grant { name: name.into(), value: value.into() }
    }
}

impl fmt::Display for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", self.name, self.value)
    }
}

/// `<name>=<value>` split at the first `=`, refused when the name does not
/// match `[a-z0-9][a-z0-9-]*` or the value is empty.
impl FromStr for Grant {
    type Err = GrantError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, value) = text.split_once('=').ok_or(GrantError::NoValue)?;
        let grant = Grant::new(name, value);
        grant.check()?;
        Ok(grant)
    }
}

impl Grant {
    fn check(&self) -> Result<(), GrantError> {
        if !is_name(&self.name) {
            return Err(GrantError::BadName);
        }
        if self.value.is_empty() {
            return Err(GrantError::EmptyValue);
        }
        Ok(())
    }
}

/// Why a text is not a grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantError {
    NoValue,
    BadName,
    EmptyValue,
}

impl fmt::Display for GrantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            GrantError::NoValue => "a grant is written <name>=<value>",
            GrantError::BadName => "a grant name is lower-case letters, digits and hyphens, and does not start with a hyphen",
            GrantError::EmptyValue => "a grant value is not empty",
        })
    }
}

impl std::error::Error for GrantError {}

/// A grant in a token, and whether a holder may pass it on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantEntry {
    #[serde(flatten)]
    pub grant: Grant,
    pub delegable: bool,
}

/// What an operator asks to sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenRequest {
    /// The operator's name for the token: not empty, at most [`LABEL_MAX`] characters.
    pub label: String,
    /// The identity the token is issued to.
    pub subject: Identity,
    /// The operator choice: the grant `operator=<handle>`, delegable or not,
    /// or `None` to leave it out. A grant in `grants` may not be named `operator`.
    pub operator_choice: Option<bool>,
    pub grants: Vec<GrantEntry>,
    pub directives: Vec<String>,
    /// When the token expires, which must be after the time it is issued, or
    /// `None` for no time to live.
    pub expires: Option<OffsetDateTime>,
}

/// A field of a [`TokenRequest`] that does not conform, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestError {
    /// The operator's handle does not match `[a-z0-9][a-z0-9-]*`.
    Operator,
    LabelEmpty,
    LabelTooLong,
    /// The grant at this index has a name that is not a grant name.
    GrantName(usize),
    GrantValueEmpty(usize),
    /// The grant at this index is named `operator`, which only the operator choice sets.
    GrantNamedOperator(usize),
    /// The grant at this index repeats an earlier one.
    GrantRepeated(usize),
    DirectiveEmpty(usize),
    /// The expiry is not after the time of issue.
    ExpiryNotInFuture,
    /// Biscuit refused to build or sign the block. This is a fault in Kynes.
    Signing(String),
}

impl RequestError {
    /// The request field the error is about, as the HTTP interface names it.
    pub fn field(&self) -> String {
        match self {
            RequestError::Operator => "operator".into(),
            RequestError::LabelEmpty | RequestError::LabelTooLong => "label".into(),
            RequestError::GrantName(i) => format!("grants[{i}].name"),
            RequestError::GrantValueEmpty(i) => format!("grants[{i}].value"),
            RequestError::GrantNamedOperator(i) | RequestError::GrantRepeated(i) => {
                format!("grants[{i}]")
            }
            RequestError::DirectiveEmpty(i) => format!("directives[{i}]"),
            RequestError::ExpiryNotInFuture => "expires-at".into(),
            RequestError::Signing(_) => "".into(),
        }
    }
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Operator => {
                f.write_str("an operator handle is lower-case letters, digits and hyphens, and does not start with a hyphen")
            }
            RequestError::LabelEmpty => f.write_str("the label is empty"),
            RequestError::LabelTooLong => {
                write!(f, "the label is longer than {LABEL_MAX} characters")
            }
            RequestError::GrantName(_) => GrantError::BadName.fmt(f),
            RequestError::GrantValueEmpty(_) => GrantError::EmptyValue.fmt(f),
            RequestError::GrantNamedOperator(_) => f.write_str("a grant named operator is set with the operator choice, not as a grant"),
            RequestError::GrantRepeated(_) => f.write_str("the same grant is given twice"),
            RequestError::DirectiveEmpty(_) => f.write_str("the directive is empty"),
            RequestError::ExpiryNotInFuture => f.write_str("the expiry is not in the future"),
            RequestError::Signing(error) => write!(f, "the token could not be signed: {error}"),
        }
    }
}

impl std::error::Error for RequestError {}

/// A signed token: its text in the wire form `kynes.<operator>.<biscuit>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    text: String,
    revocation_id: String,
}

impl Token {
    /// The token as it is passed to a holder.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The revocation identifier of the authority block, in lower-case
    /// hexadecimal: the value that revokes this token and every token
    /// delegated from it.
    pub fn revocation_id(&self) -> &str {
        &self.revocation_id
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Finds an operator's public key by their handle.
pub trait KeyLookup {
    fn public_key(&self, operator: &str) -> Option<PublicKey>;
}

impl KeyLookup for HashMap<String, PublicKey> {
    fn public_key(&self, operator: &str) -> Option<PublicKey> {
        self.get(operator).copied()
    }
}

impl<F: Fn(&str) -> Option<PublicKey>> KeyLookup for F {
    fn public_key(&self, operator: &str) -> Option<PublicKey> {
        self(operator)
    }
}

/// What a verifier knows besides the token.
pub struct Context<'a> {
    /// The current time.
    pub now: OffsetDateTime,
    /// Where operators' public keys come from.
    pub keys: &'a dyn KeyLookup,
    /// The revocation identifiers in lower-case hexadecimal, or `None` when
    /// the list is not available and revocation is not checked.
    pub revoked: Option<HashSet<String>>,
    /// The holder's identities, or `None` when the holder is not checked.
    pub holder: Option<Vec<Identity>>,
    /// The grants the caller asks about.
    pub asked: Vec<Grant>,
}

/// Why a token is not valid. The order is the order of the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    Malformed,
    UnknownOperator,
    BadSignature,
    UnsupportedVersion,
    Expired,
    Revoked,
    BrokenChain,
    NotHolder,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Malformed => "malformed",
            Reason::UnknownOperator => "unknown-operator",
            Reason::BadSignature => "bad-signature",
            Reason::UnsupportedVersion => "unsupported-version",
            Reason::Expired => "expired",
            Reason::Revoked => "revoked",
            Reason::BrokenChain => "broken-chain",
            Reason::NotHolder => "not-holder",
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A grant the caller asked about, and whether the token holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedGrant {
    #[serde(flatten)]
    pub grant: Grant,
    pub held: bool,
}

/// One delegation block, as it was read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct DelegationRecord {
    pub from: Identity,
    pub to: Identity,
    /// The grants the block keeps, whether or not they are effective.
    pub keep: Vec<Grant>,
    pub directives: Vec<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires: Option<OffsetDateTime>,
}

/// Who wrote a directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Author {
    /// The operator who signed the token.
    Operator,
    /// The `from` of the delegation that added it.
    Holder(Identity),
}

impl Serialize for Author {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Author::Operator => serializer.serialize_str("operator"),
            Author::Holder(identity) => identity.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Author {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text == "operator" {
            return Ok(Author::Operator);
        }
        text.parse().map(Author::Holder).map_err(serde::de::Error::custom)
    }
}

/// A directive that binds every holder, and who wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Directive {
    pub text: String,
    pub by: Author,
}

/// The verification result the token specification defines. It is filled in
/// as far as the token could be read, for an invalid token too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Verification {
    pub valid: bool,
    /// Why the token is not valid; `None` when it is.
    pub reason: Option<Reason>,
    /// Each grant asked about, held or not.
    pub asked: Vec<AskedGrant>,
    pub operator: Option<String>,
    pub label: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub issued: Option<OffsetDateTime>,
    pub subject: Option<Identity>,
    pub delegations: Vec<DelegationRecord>,
    /// The `to` of the last delegation, or the subject when there is none.
    pub recipient: Option<Identity>,
    /// Whether the holder rule was applied.
    pub holder_checked: bool,
    /// Whether the revocation rule was applied.
    pub revocation_checked: bool,
    /// The effective grants.
    pub grants: Vec<GrantEntry>,
    /// The effective directives, the operator's first.
    pub directives: Vec<Directive>,
    /// The effective expiry.
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires: Option<OffsetDateTime>,
    /// Whether the token is sealed; `None` when the token could not be read.
    pub sealed: Option<bool>,
}

impl Verification {
    fn empty(asked: &[Grant]) -> Self {
        Verification {
            valid: false,
            reason: Some(Reason::Malformed),
            asked: asked.iter().map(|grant| AskedGrant { grant: grant.clone(), held: false }).collect(),
            operator: None,
            label: None,
            issued: None,
            subject: None,
            delegations: Vec::new(),
            recipient: None,
            holder_checked: false,
            revocation_checked: false,
            grants: Vec::new(),
            directives: Vec::new(),
            expires: None,
            sealed: None,
        }
    }
}

/// Which grants a delegation keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Every effective grant that is delegable.
    All,
    /// These grants, each of which must be effective and delegable.
    Only(Vec<Grant>),
}

/// What a holder asks to append.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegation {
    /// The recipient.
    pub to: Identity,
    pub keep: Keep,
    /// Directives the holder adds.
    pub directives: Vec<String>,
    /// A shorter time to live, or `None` to leave the expiry as it is.
    pub expires: Option<OffsetDateTime>,
    /// Seal the new token, so that no block can be appended to it.
    pub seal: bool,
}

/// Why a delegation was not appended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The token does not verify for the holder. The verification says why;
    /// when the holder's identities are not known its reason is `not-holder`.
    Invalid(Box<Verification>),
    /// A kept grant is not an effective grant marked delegable.
    GrantNotDelegable(Grant),
    /// The new expiry is later than the token's effective expiry.
    ExpiryTooLate { requested: OffsetDateTime, effective: OffsetDateTime },
    /// The token is sealed.
    Sealed,
}

impl Refusal {
    /// The reason the token specification names.
    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::Invalid(verification) => verification.reason.unwrap_or(Reason::Malformed).as_str(),
            Refusal::GrantNotDelegable(_) => "grant-not-delegable",
            Refusal::ExpiryTooLate { .. } => "expiry-too-late",
            Refusal::Sealed => "sealed",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Invalid(_) => write!(f, "the token is not valid: {}", self.reason()),
            Refusal::GrantNotDelegable(grant) => {
                write!(f, "{grant} is not a grant this token lets you pass on")
            }
            Refusal::ExpiryTooLate { requested, effective } => {
                write!(f, "the expiry {} is later than the token's own, {}", rfc3339(*requested), rfc3339(*effective))
            }
            Refusal::Sealed => f.write_str("the token is sealed"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Signs `request` for `operator` with `key` at `now`.
pub fn issue(request: &TokenRequest, operator: &str, key: &PrivateKey, now: OffsetDateTime) -> Result<Token, RequestError> {
    let block = authority_block(request, operator, now)?;
    let biscuit = block.sign(key).map_err(|error| RequestError::Signing(error.to_string()))?;
    wire(operator, &biscuit).map_err(|error| RequestError::Signing(error.to_string()))
}

/// The authority block [`issue`] would sign, as Datalog text for the operator
/// to read. It is checked by the same code as [`issue`].
pub fn preview(request: &TokenRequest, operator: &str, now: OffsetDateTime) -> Result<String, RequestError> {
    Ok(authority_block(request, operator, now)?.render())
}

fn authority_block(request: &TokenRequest, operator: &str, now: OffsetDateTime) -> Result<BlockContent, RequestError> {
    let now = seconds(now);
    if !is_name(operator) {
        return Err(RequestError::Operator);
    }
    if request.label.is_empty() {
        return Err(RequestError::LabelEmpty);
    }
    if request.label.chars().count() > LABEL_MAX {
        return Err(RequestError::LabelTooLong);
    }
    let mut seen = HashSet::new();
    for (index, entry) in request.grants.iter().enumerate() {
        match entry.grant.check() {
            Err(GrantError::BadName | GrantError::NoValue) => {
                return Err(RequestError::GrantName(index));
            }
            Err(GrantError::EmptyValue) => return Err(RequestError::GrantValueEmpty(index)),
            Ok(()) => {}
        }
        if entry.grant.name == OPERATOR_GRANT {
            return Err(RequestError::GrantNamedOperator(index));
        }
        if !seen.insert(&entry.grant) {
            return Err(RequestError::GrantRepeated(index));
        }
    }
    if let Some(index) = request.directives.iter().position(String::is_empty) {
        return Err(RequestError::DirectiveEmpty(index));
    }
    let expires = request.expires.map(seconds);
    if expires.is_some_and(|at| at <= now) {
        return Err(RequestError::ExpiryNotInFuture);
    }

    let operator_choice = request.operator_choice.map(|delegable| GrantEntry { grant: Grant::new(OPERATOR_GRANT, operator), delegable });
    let mut block = BlockContent::default();
    block.version(VERSION);
    block.issuer(operator);
    block.label(&request.label);
    block.issued(now);
    block.subject(request.subject.kind().as_str(), request.subject.id());
    for entry in operator_choice.iter().chain(&request.grants) {
        block.grant(&entry.grant.name, &entry.grant.value);
        if entry.delegable {
            block.delegable(&entry.grant.name, &entry.grant.value);
        }
    }
    for directive in &request.directives {
        block.directive(directive);
    }
    if let Some(at) = expires {
        block.expires(at);
    }
    Ok(block)
}

/// Appends `delegation` to `token` for the holder in `context`, after the
/// token verifies for that holder.
pub fn delegate(token: &str, delegation: &Delegation, context: &Context) -> Result<Token, Refusal> {
    let examined = examine(token, context);
    let mut verification = examined.verification;
    if verification.valid && !verification.holder_checked {
        verification.valid = false;
        verification.reason = Some(Reason::NotHolder);
        for asked in &mut verification.asked {
            asked.held = false;
        }
    }
    let (Some(read), true) = (examined.read, verification.valid) else {
        return Err(Refusal::Invalid(Box::new(verification)));
    };
    if verification.sealed == Some(true) {
        return Err(Refusal::Sealed);
    }
    let passable: Vec<&Grant> = verification.grants.iter().filter(|entry| entry.delegable).map(|entry| &entry.grant).collect();
    let kept: Vec<&Grant> = match &delegation.keep {
        Keep::All => passable.clone(),
        Keep::Only(grants) => {
            if let Some(grant) = grants.iter().find(|grant| !passable.contains(grant)) {
                return Err(Refusal::GrantNotDelegable(grant.clone()));
            }
            let mut unique = Vec::new();
            for grant in grants {
                if !unique.contains(&grant) {
                    unique.push(grant);
                }
            }
            unique
        }
    };
    let expires = delegation.expires.map(seconds);
    if let (Some(requested), Some(effective)) = (expires, verification.expires)
        && requested > effective
    {
        return Err(Refusal::ExpiryTooLate { requested, effective });
    }
    let from = read.matched;

    let mut block = BlockContent::default();
    block.delegation((from.kind().as_str(), from.id()), (delegation.to.kind().as_str(), delegation.to.id()));
    for grant in kept {
        block.keep(&grant.name, &grant.value);
    }
    for directive in &delegation.directives {
        block.directive(directive);
    }
    if let Some(at) = expires {
        block.expires(at);
    }
    let appended = block.append_to(&read.biscuit).and_then(|biscuit| if delegation.seal { biscuit.seal() } else { Ok(biscuit) });
    let operator = verification.operator.clone().unwrap_or_default();
    match appended.and_then(|biscuit| wire(&operator, &biscuit)) {
        Ok(token) => Ok(token),
        Err(_) => {
            verification.valid = false;
            verification.reason = Some(Reason::Malformed);
            Err(Refusal::Invalid(Box::new(verification)))
        }
    }
}

/// Verifies `token` with what `context` knows, applying the rules of the
/// token specification in order.
pub fn verify(token: &str, context: &Context) -> Verification {
    examine(token, context).verification
}

/// The operator's handle in a token's wire form: whose public key the
/// token needs. `None` when the text does not have the wire form. It says
/// nothing about whether the token is valid.
pub fn operator_of(token: &str) -> Option<&str> {
    split_wire(token).map(|(operator, _)| operator)
}

/// Whether the text has a token's wire form, down to a Biscuit that can be
/// read. It says nothing about whether the token is valid.
pub fn has_wire_form(token: &str) -> bool {
    split_wire(token).is_some_and(|(_, encoded)| UnverifiedBiscuit::from_base64(encoded).is_ok())
}

/// `kynes.<operator>.<biscuit>` split into the operator and the Biscuit part.
fn split_wire(token: &str) -> Option<(&str, &str)> {
    token.strip_prefix("kynes.").and_then(|rest| rest.split_once('.')).filter(|(operator, _)| is_name(operator))
}

/// What [`delegate`] needs from a token that verified for its holder.
struct Read {
    biscuit: Biscuit,
    /// The holder identity that matched the current recipient.
    matched: Identity,
}

struct Examined {
    verification: Verification,
    read: Option<Read>,
}

fn examine(token: &str, context: &Context) -> Examined {
    let mut result = Verification::empty(&context.asked);
    let fail = |mut result: Verification, reason: Reason| {
        result.valid = false;
        result.reason = Some(reason);
        Examined { verification: result, read: None }
    };

    // 1. The wire form, and the Biscuit part parses.
    let Some((operator, encoded)) = split_wire(token) else {
        return fail(result, Reason::Malformed);
    };
    result.operator = Some(operator.to_owned());
    let Ok(unverified) = UnverifiedBiscuit::from_base64(encoded) else {
        return fail(result, Reason::Malformed);
    };

    // 2. The operator has a known public key.
    let Some(key) = context.keys.public_key(operator) else {
        return fail(result, Reason::UnknownOperator);
    };

    // 3. The signature chain verifies against that key.
    let Ok(biscuit) = unverified.verify(key) else {
        return fail(result, Reason::BadSignature);
    };
    result.sealed = Some(biscuit.container().proof.is_sealed());

    // 4. The content of every block.
    let now = seconds(context.now);
    let Ok(mut authorizer) = datalog::authorizer(&biscuit, now) else {
        return fail(result, Reason::Malformed);
    };
    let Ok(blocks) = datalog::read_blocks(&authorizer) else {
        return fail(result, Reason::Malformed);
    };
    let content = match Content::read(&blocks, operator) {
        Ok(content) => content,
        Err(reason) => return fail(result, reason),
    };
    content.fill(&mut result);

    // 5. Every check passes at `now`.
    match authorizer.authorize() {
        Ok(_) => {}
        Err(biscuit_auth::error::Token::FailedLogic(_)) => return fail(result, Reason::Expired),
        Err(_) => return fail(result, Reason::Malformed),
    }

    // 6. No block is revoked.
    if let Some(revoked) = &context.revoked {
        result.revocation_checked = true;
        let revoked: HashSet<String> = revoked.iter().map(|id| id.to_ascii_lowercase()).collect();
        if biscuit.revocation_identifiers().iter().any(|id| revoked.contains(&hex(id))) {
            return fail(result, Reason::Revoked);
        }
    }

    // 7. The chain is unbroken.
    let mut previous = &content.subject;
    for delegation in &content.delegations {
        if !delegation.from.matches(previous) {
            return fail(result, Reason::BrokenChain);
        }
        previous = &delegation.to;
    }

    // 8. The holder holds the token.
    let recipient = previous;
    let mut matched = None;
    if let Some(holder) = &context.holder {
        result.holder_checked = true;
        matched = holder.iter().find(|identity| identity.matches(recipient));
        if matched.is_none() {
            return fail(result, Reason::NotHolder);
        }
    }

    result.valid = true;
    result.reason = None;
    for asked in &mut result.asked {
        asked.held = result.grants.iter().any(|entry| entry.grant == asked.grant);
    }
    Examined { verification: result, read: matched.map(|matched| Read { biscuit, matched: matched.clone() }) }
}

/// The content of a token's blocks, read by the block that carries each fact.
struct Content {
    label: String,
    issued: OffsetDateTime,
    subject: Identity,
    /// The authority block's grants, each marked delegable or not.
    grants: Vec<GrantEntry>,
    directives: Vec<String>,
    expires: Option<OffsetDateTime>,
    delegations: Vec<DelegationRecord>,
}

impl Content {
    fn read(blocks: &[RawBlock], operator: &str) -> Result<Self, Reason> {
        let (authority, later) = blocks.split_first().ok_or(Reason::Malformed)?;
        let mut content = Content::authority(authority, operator)?;
        for block in later {
            content.delegations.push(Content::delegation(block)?);
        }
        Ok(content)
    }

    fn authority(block: &RawBlock, operator: &str) -> Result<Self, Reason> {
        let mut facts = Facts::new(block);
        // The version comes first: a token of another version is reported as
        // such, whatever else its blocks hold.
        let version = facts.take("kynes", |values| match values {
            [Value::Integer(version)] => Some(*version),
            _ => None,
        })?;
        match version.as_slice() {
            [VERSION] => {}
            [_] => return Err(Reason::UnsupportedVersion),
            _ => return Err(Reason::Malformed),
        }
        let issuer = facts.one("issuer", one_text)?;
        if issuer != operator {
            return Err(Reason::Malformed);
        }
        let label = facts.one("label", one_text)?;
        let issued = facts.one("issued", one_date)?;
        let subject = facts.one("subject", identity)?;
        let grants = facts.take("grant", two_texts)?;
        let mut unique = HashSet::new();
        for (name, value) in &grants {
            Grant::new(name, value).check().map_err(|_| Reason::Malformed)?;
            if !unique.insert((name, value)) {
                return Err(Reason::Malformed);
            }
        }
        let delegable: HashSet<(String, String)> = facts.unique("delegable", two_texts)?;
        if delegable.iter().any(|pair| !grants.contains(pair)) {
            return Err(Reason::Malformed);
        }
        let directives = facts.take("directive", one_text)?;
        let expires = facts.expiry()?;
        facts.finish()?;
        Ok(Content {
            label,
            issued,
            subject,
            grants: grants
                .into_iter()
                .map(|(name, value)| GrantEntry {
                    delegable: delegable.contains(&(name.clone(), value.clone())),
                    grant: Grant::new(name, value),
                })
                .collect(),
            directives,
            expires,
            delegations: Vec::new(),
        })
    }

    fn delegation(block: &RawBlock) -> Result<DelegationRecord, Reason> {
        let mut facts = Facts::new(block);
        let (from, to) = facts.one("delegation", |values| match values {
            [Value::Text(fk), Value::Text(fi), Value::Text(tk), Value::Text(ti)] => {
                Some((Identity::new(fk.parse().ok()?, fi.clone()).ok()?, Identity::new(tk.parse().ok()?, ti.clone()).ok()?))
            }
            _ => None,
        })?;
        let keep = facts.take("keep", two_texts)?;
        let mut unique = HashSet::new();
        if !keep.iter().all(|pair| unique.insert(pair)) {
            return Err(Reason::Malformed);
        }
        let directives = facts.take("directive", one_text)?;
        let expires = facts.expiry()?;
        facts.finish()?;
        Ok(DelegationRecord {
            from,
            to,
            keep: keep.into_iter().map(|(name, value)| Grant::new(name, value)).collect(),
            directives,
            expires,
        })
    }

    /// Writes the effective content into `result`.
    fn fill(&self, result: &mut Verification) {
        result.label = Some(self.label.clone());
        result.issued = Some(self.issued);
        result.subject = Some(self.subject.clone());
        result.delegations = self.delegations.clone();
        result.recipient = Some(self.delegations.last().map_or(&self.subject, |delegation| &delegation.to).clone());
        result.grants = if self.delegations.is_empty() {
            self.grants.clone()
        } else {
            self.grants
                .iter()
                .filter(|entry| entry.delegable && self.delegations.iter().all(|delegation| delegation.keep.contains(&entry.grant)))
                .cloned()
                .collect()
        };
        result.directives = self
            .directives
            .iter()
            .map(|text| Directive { text: text.clone(), by: Author::Operator })
            .chain(self.delegations.iter().flat_map(|delegation| {
                delegation.directives.iter().map(|text| Directive { text: text.clone(), by: Author::Holder(delegation.from.clone()) })
            }))
            .collect();
        result.expires = self.delegations.iter().filter_map(|delegation| delegation.expires).chain(self.expires).min();
    }
}

/// The facts of one block, taken by name until none is left.
struct Facts<'a> {
    remaining: Vec<&'a RawFact>,
    checks: &'a [Option<OffsetDateTime>],
    foreign: bool,
}

impl<'a> Facts<'a> {
    fn new(block: &'a RawBlock) -> Self {
        Facts { remaining: block.facts.iter().collect(), checks: &block.checks, foreign: block.foreign }
    }

    /// Every fact named `name`, each read by `read`.
    fn take<T>(&mut self, name: &str, read: impl Fn(&[Value]) -> Option<T>) -> Result<Vec<T>, Reason> {
        let (named, rest) = self.remaining.iter().partition(|fact| fact.name == name);
        self.remaining = rest;
        named.into_iter().map(|fact: &RawFact| read(&fact.values).ok_or(Reason::Malformed)).collect()
    }

    /// The one fact named `name`.
    fn one<T>(&mut self, name: &str, read: impl Fn(&[Value]) -> Option<T>) -> Result<T, Reason> {
        let mut all = self.take(name, read)?;
        match all.len() {
            1 => Ok(all.remove(0)),
            _ => Err(Reason::Malformed),
        }
    }

    /// Every fact named `name`, none repeated.
    fn unique<T: Eq + std::hash::Hash>(&mut self, name: &str, read: impl Fn(&[Value]) -> Option<T>) -> Result<HashSet<T>, Reason> {
        let all = self.take(name, read)?;
        let count = all.len();
        let set: HashSet<T> = all.into_iter().collect();
        if set.len() == count { Ok(set) } else { Err(Reason::Malformed) }
    }

    /// The `expires` fact together with its check, or neither.
    fn expiry(&mut self) -> Result<Option<OffsetDateTime>, Reason> {
        let expires = self.take("expires", one_date)?;
        match (expires.as_slice(), self.checks) {
            ([], []) => Ok(None),
            ([at], [Some(checked)]) if at == checked => Ok(Some(*at)),
            _ => Err(Reason::Malformed),
        }
    }

    /// Fails when a fact of another name, a rule or a scope is left.
    fn finish(self) -> Result<(), Reason> {
        if self.remaining.is_empty() && !self.foreign { Ok(()) } else { Err(Reason::Malformed) }
    }
}

fn one_text(values: &[Value]) -> Option<String> {
    match values {
        [Value::Text(text)] => Some(text.clone()),
        _ => None,
    }
}

fn one_date(values: &[Value]) -> Option<OffsetDateTime> {
    match values {
        [Value::Date(at)] => Some(*at),
        _ => None,
    }
}

fn two_texts(values: &[Value]) -> Option<(String, String)> {
    match values {
        [Value::Text(a), Value::Text(b)] => Some((a.clone(), b.clone())),
        _ => None,
    }
}

fn identity(values: &[Value]) -> Option<Identity> {
    let (kind, id) = two_texts(values)?;
    Identity::new(kind.parse().ok()?, id).ok()
}

/// The token in the wire form, with its authority block's revocation identifier.
fn wire(operator: &str, biscuit: &Biscuit) -> Result<Token, biscuit_auth::error::Token> {
    let revocation_id = biscuit.revocation_identifiers().first().map(|id| hex(id)).unwrap_or_default();
    Ok(Token { text: format!("kynes.{operator}.{}", biscuit.to_base64()?), revocation_id })
}

/// Whether `text` is an operator's handle, as the wire form requires.
pub fn is_handle(text: &str) -> bool {
    is_name(text)
}

/// Whether `text` is a grant name.
pub fn is_grant_name(text: &str) -> bool {
    is_name(text)
}

/// Whether `text` matches `[a-z0-9][a-z0-9-]*`.
fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// `at` without its fraction of a second, which a Biscuit date cannot hold.
fn seconds(at: OffsetDateTime) -> OffsetDateTime {
    at.replace_nanosecond(0).unwrap_or(at)
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339).unwrap_or_else(|_| at.to_string())
}
