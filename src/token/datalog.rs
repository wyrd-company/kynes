//! The only code in Kynes that writes Datalog or reads Biscuit facts.
//!
//! Building: every value that comes from a person or an environment is bound
//! as a Datalog parameter, and the Datalog source around it is a constant here.
//!
//! Reading: an authorizer's policies see only the authority block, and
//! `Authorizer::dump()` drops the block a fact came from. The raw snapshot
//! keeps each block apart (`world.blocks[i]`), so [`read_blocks`] decodes it
//! and returns the facts and checks of each block by position. The text Biscuit
//! prints for a block is never parsed.

use std::collections::HashMap;
use std::time::Duration;

use biscuit_auth::builder::{BiscuitBuilder, BlockBuilder, Check, CheckKind, Convert, Fact, Op, Term};
use biscuit_auth::datalog::SymbolTable;
use biscuit_auth::format::{convert, schema};
use biscuit_auth::{Authorizer, Biscuit};
use prost::Message;
use time::OffsetDateTime;

/// A value of a fact as Kynes reads it. Anything else Biscuit can hold is
/// [`Value::Other`], which no Kynes fact accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Value {
    Integer(i64),
    Text(String),
    Date(OffsetDateTime),
    Other,
}

/// One fact of one block: its name and its values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RawFact {
    pub name: String,
    pub values: Vec<Value>,
}

/// The content of one block, read from the authorizer's raw snapshot.
#[derive(Clone, Debug, Default)]
pub(super) struct RawBlock {
    pub facts: Vec<RawFact>,
    /// For each check, the expiry it enforces when it is exactly Kynes's
    /// expiry check, or `None` when it is any other check.
    pub checks: Vec<Option<OffsetDateTime>>,
    /// Whether the block holds rules, scope annotations or an external
    /// signature, none of which a Kynes block has.
    pub foreign: bool,
}

/// One fact to write: a constant Datalog source and its bound parameters.
struct Statement {
    source: &'static str,
    params: Vec<(&'static str, Term)>,
}

/// Collects the facts and the expiry of one block before it is built.
#[derive(Default)]
pub(super) struct BlockContent {
    statements: Vec<Statement>,
    expires: Option<OffsetDateTime>,
}

impl BlockContent {
    fn push(&mut self, source: &'static str, params: Vec<(&'static str, Term)>) {
        self.statements.push(Statement { source, params });
    }

    pub fn version(&mut self, version: i64) {
        self.push("kynes({v})", vec![("v", Term::Integer(version))]);
    }

    pub fn issuer(&mut self, operator: &str) {
        self.push("issuer({o})", vec![("o", text(operator))]);
    }

    pub fn label(&mut self, label: &str) {
        self.push("label({l})", vec![("l", text(label))]);
    }

    pub fn issued(&mut self, at: OffsetDateTime) {
        self.push("issued({t})", vec![("t", date(at))]);
    }

    pub fn subject(&mut self, kind: &str, id: &str) {
        self.push("subject({k}, {i})", vec![("k", text(kind)), ("i", text(id))]);
    }

    pub fn grant(&mut self, name: &str, value: &str) {
        self.push("grant({n}, {v})", vec![("n", text(name)), ("v", text(value))]);
    }

    pub fn delegable(&mut self, name: &str, value: &str) {
        self.push("delegable({n}, {v})", vec![("n", text(name)), ("v", text(value))]);
    }

    pub fn directive(&mut self, directive: &str) {
        self.push("directive({d})", vec![("d", text(directive))]);
    }

    pub fn delegation(&mut self, from: (&str, &str), to: (&str, &str)) {
        self.push(
            "delegation({fk}, {fi}, {tk}, {ti})",
            vec![("fk", text(from.0)), ("fi", text(from.1)), ("tk", text(to.0)), ("ti", text(to.1))],
        );
    }

    pub fn keep(&mut self, name: &str, value: &str) {
        self.push("keep({n}, {v})", vec![("n", text(name)), ("v", text(value))]);
    }

    /// The `expires` fact and the check that enforces it.
    pub fn expires(&mut self, at: OffsetDateTime) {
        self.push("expires({t})", vec![("t", date(at))]);
        self.expires = Some(at);
    }

    fn into_block(self) -> Result<BlockBuilder, biscuit_auth::error::Token> {
        let mut block = BlockBuilder::new();
        for statement in self.statements {
            let params = statement.params.into_iter().map(|(name, term)| (name.to_owned(), term)).collect();
            block = block.code_with_params(statement.source, params, HashMap::new())?;
        }
        if let Some(at) = self.expires {
            block = block.check(expiry_check(at)?)?;
        }
        Ok(block)
    }

    /// The Datalog text of the block, for a person to read before it is
    /// signed. Biscuit prints strings without escaping them, so a value
    /// holding a quote would read as more facts than the block has; here each
    /// value is written as a Datalog literal that parses back to itself.
    pub fn render(&self) -> String {
        let mut text = String::new();
        for statement in &self.statements {
            let mut line = statement.source.to_owned();
            for (name, term) in &statement.params {
                line = line.replace(&format!("{{{name}}}"), &literal(term));
            }
            text.push_str(&line);
            text.push_str(";\n");
        }
        if let Some(at) = self.expires {
            text.push_str(&format!("check if time($t), $t <= {};\n", literal(&date(at))));
        }
        text
    }

    /// Signs the block as the authority block of a new token.
    pub fn sign(self, key: &biscuit_auth::PrivateKey) -> Result<Biscuit, biscuit_auth::error::Token> {
        BiscuitBuilder::new().merge(self.into_block()?).build(key)
    }

    /// Appends the block to `token` as a delegation.
    pub fn append_to(self, token: &Biscuit) -> Result<Biscuit, biscuit_auth::error::Token> {
        token.append(self.into_block()?)
    }
}

/// `term` as a Datalog literal: a string quoted with `\\`, `"` and new lines
/// escaped as the Datalog grammar reads them, a date in RFC 3339.
fn literal(term: &Term) -> String {
    match term {
        Term::Str(text) => {
            let mut out = String::with_capacity(text.len() + 2);
            out.push('"');
            for c in text.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '"' => out.push_str("\\\""),
                    '\n' => out.push_str("\\n"),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Term::Date(seconds) => i64::try_from(*seconds)
            .ok()
            .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
            .and_then(|at| at.format(&time::format_description::well_known::Rfc3339).ok())
            .unwrap_or_default(),
        term => term.to_string(),
    }
}

fn text(value: &str) -> Term {
    Term::Str(value.to_owned())
}

fn date(at: OffsetDateTime) -> Term {
    Term::Date(at.unix_timestamp().max(0) as u64)
}

/// `check if time($t), $t <= <at>`: the one check a Kynes block may hold.
fn expiry_check(at: OffsetDateTime) -> Result<Check, biscuit_auth::error::Token> {
    let mut check = Check::try_from("check if time($t), $t <= {expires}")?;
    check.set("expires", date(at))?;
    Ok(check)
}

/// An authorizer for `token` that knows the time `now`, allows everything, and
/// gives up after one second.
pub(super) fn authorizer(token: &Biscuit, now: OffsetDateTime) -> Result<Authorizer, biscuit_auth::error::Token> {
    let limits = biscuit_auth::AuthorizerLimits { max_time: Duration::from_secs(1), ..Default::default() };
    biscuit_auth::AuthorizerBuilder::new()
        .code_with_params("time({now}); allow if true;", HashMap::from([("now".to_owned(), date(now))]), HashMap::new())?
        .set_limits(limits)
        .build(token)
}

/// The facts and checks of each block of the token an authorizer was built
/// for, in block order: the authority block first.
pub(super) fn read_blocks(authorizer: &Authorizer) -> Result<Vec<RawBlock>, ReadError> {
    let bytes = authorizer.to_raw_snapshot().map_err(|_| ReadError)?;
    let snapshot = schema::AuthorizerSnapshot::decode(bytes.as_slice()).map_err(|_| ReadError)?;
    let symbols = SymbolTable::from(snapshot.world.symbols).map_err(|_| ReadError)?;
    snapshot.world.blocks.iter().map(|block| read_block(block, &symbols)).collect()
}

/// The snapshot could not be decoded.
#[derive(Debug)]
pub(super) struct ReadError;

fn read_block(block: &schema::SnapshotBlock, symbols: &SymbolTable) -> Result<RawBlock, ReadError> {
    let block = convert::proto_snapshot_block_to_token_block(block, symbols).map_err(|_| ReadError)?;
    let facts = block
        .facts
        .iter()
        .map(|fact| {
            let fact = Fact::convert_from(fact, symbols).map_err(|_| ReadError)?;
            Ok(RawFact { name: fact.predicate.name, values: fact.predicate.terms.iter().map(value).collect() })
        })
        .collect::<Result<_, ReadError>>()?;
    let checks = block
        .checks
        .iter()
        .map(|check| {
            let check = Check::convert_from(check, symbols).map_err(|_| ReadError)?;
            Ok(expiry_of(&check))
        })
        .collect::<Result<_, ReadError>>()?;
    Ok(RawBlock { facts, checks, foreign: !block.rules.is_empty() || !block.scopes.is_empty() || block.external_key.is_some() })
}

fn value(term: &Term) -> Value {
    match term {
        Term::Integer(i) => Value::Integer(*i),
        Term::Str(s) => Value::Text(s.clone()),
        Term::Date(seconds) => {
            i64::try_from(*seconds).ok().and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok()).map_or(Value::Other, Value::Date)
        }
        _ => Value::Other,
    }
}

/// The expiry `check` enforces, when it is exactly `check if time($t), $t <= <date>`.
fn expiry_of(check: &Check) -> Option<OffsetDateTime> {
    let [query] = check.queries.as_slice() else {
        return None;
    };
    if check.kind != CheckKind::One || !query.scopes.is_empty() {
        return None;
    }
    let Value::Date(at) = query
        .expressions
        .first()
        .and_then(|e| match e.ops.get(1) {
            Some(Op::Value(term)) => Some(value(term)),
            _ => None,
        })
        .unwrap_or(Value::Other)
    else {
        return None;
    };
    let expected = expiry_check(at).ok()?;
    let [wanted] = expected.queries.as_slice() else {
        return None;
    };
    // The builder keeps the bound date beside the expression until the check
    // is serialized, so put it in place before comparing.
    let bound = Op::Value(date(at));
    let wanted_expressions: Vec<Vec<Op>> = wanted
        .expressions
        .iter()
        .map(|expression| {
            expression
                .ops
                .iter()
                .map(|op| match op {
                    Op::Value(Term::Parameter(_)) => bound.clone(),
                    op => op.clone(),
                })
                .collect()
        })
        .collect();
    let expressions: Vec<Vec<Op>> = query.expressions.iter().map(|e| e.ops.clone()).collect();
    (query.head == wanted.head && query.body == wanted.body && expressions == wanted_expressions).then_some(at)
}
