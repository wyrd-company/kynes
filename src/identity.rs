//! The holder's identities: detecting them from the environment and parsing `<kind>:<id>`.
//!
//! `docs/specifications/token.yml` defines identities under "Identities" and
//! how a holder's are detected under "Holder identities".

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// What an identity names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// A T3 Code thread; the id is the thread id.
    T3Thread,
    /// A Dagu DAG; the id is the DAG name, and it stands for every run of it.
    DaguWorkflow,
    /// One run of a Dagu DAG; the id is `<DAG name>/<run id>`.
    DaguRun,
    /// Anything else; the id is any text.
    Other,
}

impl Kind {
    /// Every kind, in the order the specification lists them.
    pub const ALL: [Kind; 4] = [Kind::T3Thread, Kind::DaguWorkflow, Kind::DaguRun, Kind::Other];

    /// The kind as it is written before the `:`.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::T3Thread => "t3-thread",
            Kind::DaguWorkflow => "dagu-workflow",
            Kind::DaguRun => "dagu-run",
            Kind::Other => "other",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Kind {
    type Err = IdentityError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Kind::ALL.into_iter().find(|kind| kind.as_str() == text).ok_or_else(|| IdentityError::UnknownKind(text.to_owned()))
    }
}

/// A subject, a holder or one end of a delegation: a kind and an id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Identity {
    kind: Kind,
    id: String,
}

/// Why a text or a kind and id is not an identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityError {
    /// The text has no `:` between the kind and the id.
    NoKind,
    /// The kind is not one of the four.
    UnknownKind(String),
    /// The id is empty.
    EmptyId,
    /// A `dagu-run` id is not `<DAG name>/<run id>` with both parts present.
    BadRun,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IdentityError::NoKind => f.write_str("an identity is written <kind>:<id>"),
            IdentityError::UnknownKind(kind) => {
                write!(f, "{kind:?} is not a kind of identity; use t3-thread, dagu-workflow, dagu-run or other")
            }
            IdentityError::EmptyId => f.write_str("the id after the kind is empty"),
            IdentityError::BadRun => f.write_str("a dagu-run id is <DAG name>/<run id>, with neither part empty"),
        }
    }
}

impl std::error::Error for IdentityError {}

impl Identity {
    /// An identity of `kind` with `id`, refused when the id does not fit the kind.
    pub fn new(kind: Kind, id: impl Into<String>) -> Result<Self, IdentityError> {
        let id = id.into();
        if id.is_empty() {
            return Err(IdentityError::EmptyId);
        }
        if kind == Kind::DaguRun {
            match id.rsplit_once('/') {
                Some((name, run)) if !name.is_empty() && !run.is_empty() => {}
                _ => return Err(IdentityError::BadRun),
            }
        }
        Ok(Identity { kind, id })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether this identity matches `target`: they are equal, or the target is
    /// `dagu-workflow:<name>` and this is a run of that DAG.
    pub fn matches(&self, target: &Identity) -> bool {
        if self == target {
            return true;
        }
        match (self.kind, target.kind) {
            (Kind::DaguRun, Kind::DaguWorkflow) => self.id.rsplit_once('/').is_some_and(|(name, _)| name == target.id),
            _ => false,
        }
    }
}

impl fmt::Display for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind, self.id)
    }
}

impl FromStr for Identity {
    type Err = IdentityError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (kind, id) = text.split_once(':').ok_or(IdentityError::NoKind)?;
        Identity::new(kind.parse()?, id)
    }
}

impl Serialize for Identity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Identity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The holder's identities found in `environment`, in this order: the T3 Code
/// thread from `T3CODE_THREAD_ID`, then the Dagu run from `DAG_NAME` and
/// `DAG_RUN_ID`. A variable that is unset or empty gives nothing.
pub fn detect(environment: &HashMap<String, String>) -> Vec<Identity> {
    let get = |name: &str| environment.get(name).map(String::as_str).filter(|value| !value.is_empty());
    let mut identities = Vec::new();
    if let Some(Ok(thread)) = get("T3CODE_THREAD_ID").map(|id| Identity::new(Kind::T3Thread, id)) {
        identities.push(thread);
    }
    if let (Some(name), Some(run)) = (get("DAG_NAME"), get("DAG_RUN_ID"))
        && let Ok(identity) = Identity::new(Kind::DaguRun, format!("{name}/{run}"))
    {
        identities.push(identity);
    }
    identities
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    fn id(text: &str) -> Identity {
        text.parse().unwrap()
    }

    #[test]
    fn parses_each_kind_and_splits_at_the_first_colon() {
        assert_eq!(id("t3-thread:a:b").id(), "a:b");
        assert_eq!(id("dagu-workflow:release").kind(), Kind::DaguWorkflow);
        assert_eq!(id("dagu-run:release/42").kind(), Kind::DaguRun);
        assert_eq!(id("other:anything at all").kind(), Kind::Other);
    }

    #[test]
    fn refuses_what_is_not_an_identity() {
        assert_eq!("t3-thread".parse::<Identity>(), Err(IdentityError::NoKind));
        assert_eq!("person:bob".parse::<Identity>(), Err(IdentityError::UnknownKind("person".into())));
        assert_eq!("other:".parse::<Identity>(), Err(IdentityError::EmptyId));
        for run in ["dagu-run:release", "dagu-run:/42", "dagu-run:release/"] {
            assert_eq!(run.parse::<Identity>(), Err(IdentityError::BadRun), "{run}");
        }
    }

    #[test]
    fn a_run_id_splits_at_its_last_slash() {
        let run = id("dagu-run:group/release/42");
        assert!(run.matches(&id("dagu-workflow:group/release")));
        assert!(!run.matches(&id("dagu-workflow:group")));
    }

    #[test]
    fn matches_equal_identities_and_a_run_of_a_workflow_only() {
        assert!(id("t3-thread:x").matches(&id("t3-thread:x")));
        assert!(!id("t3-thread:x").matches(&id("t3-thread:y")));
        assert!(id("dagu-run:release/42").matches(&id("dagu-workflow:release")));
        assert!(!id("dagu-run:releases/42").matches(&id("dagu-workflow:release")));
        assert!(!id("dagu-workflow:release").matches(&id("dagu-run:release/42")));
        assert!(!id("other:release").matches(&id("dagu-workflow:release")));
    }

    #[test]
    fn detects_a_thread_and_a_run() {
        let found = detect(&env(&[("T3CODE_THREAD_ID", "abc"), ("DAG_NAME", "release"), ("DAG_RUN_ID", "42")]));
        assert_eq!(found, vec![id("t3-thread:abc"), id("dagu-run:release/42")]);
    }

    #[test]
    fn detects_nothing_from_empty_or_partial_variables() {
        assert!(detect(&env(&[])).is_empty());
        assert!(detect(&env(&[("T3CODE_THREAD_ID", "")])).is_empty());
        assert!(detect(&env(&[("DAG_NAME", "release")])).is_empty());
        assert!(detect(&env(&[("DAG_NAME", "release"), ("DAG_RUN_ID", "")])).is_empty());
        assert!(detect(&env(&[("DAG_NAME", ""), ("DAG_RUN_ID", "42")])).is_empty());
    }
}
