//! What templates, vouchers and the requests for them state about a token, in one form: [`Terms`], a token request without its subject and with a lifetime in place of an expiry, and with the [`Limits`] of a voucher.
//!
//! Everything here is pure: the time comes in as an argument. What a label, a grant or a directive may hold is the `token` module's to say, so terms are checked as the token request they make.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize};
use time::{Duration, OffsetDateTime};

use crate::identity::{Identity, Kind};
use crate::token::{self, Grant, GrantEntry, TokenRequest};

/// A field that does not conform, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nonconforming {
    /// The field, as the HTTP interface names it.
    pub field: String,
    pub reason: String,
}

impl Nonconforming {
    pub fn new(field: impl Into<String>, reason: impl Into<String>) -> Nonconforming {
        Nonconforming { field: field.into(), reason: reason.into() }
    }
}

/// The operator choice. In a template it stands for whoever signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorChoice {
    pub delegable: bool,
}

/// A grant of [`Terms`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermsGrant {
    pub name: String,
    /// `None` where a template leaves it blank, which has to be said: a grant without the field is refused.
    #[serde(deserialize_with = "stated")]
    pub value: Option<String>,
    pub delegable: bool,
}

/// Reads a field that may be null and may not be missing.
fn stated<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(deserializer)
}

/// Terms and limits, as they are sent, stored and returned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Terms {
    pub label: String,
    #[serde(default)]
    pub operator_choice: Option<OperatorChoice>,
    #[serde(default)]
    pub grants: Vec<TermsGrant>,
    #[serde(default)]
    pub directives: Vec<String>,
    /// Counted from each token's signing. `None` for tokens that do not expire.
    #[serde(default)]
    pub lifetime_seconds: Option<i64>,
    #[serde(default)]
    pub limits: Option<Limits>,
}

/// What ends a voucher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Limits {
    /// A template never has it, because it would have passed by the time the template is used.
    #[serde(default, with = "time::serde::rfc3339::option", skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<OffsetDateTime>,
    /// Counted from the voucher's creation.
    #[serde(default)]
    pub valid_for_seconds: Option<i64>,
    #[serde(default)]
    pub max_tokens: Option<i64>,
}

impl Terms {
    /// The request for a token on these terms for `subject`, signed at `now`. A grant left blank is refused, and the `token` module checks the rest.
    pub fn to_request(&self, subject: Identity, now: OffsetDateTime) -> Result<TokenRequest, Nonconforming> {
        let grant = |(index, row): (usize, &TermsGrant)| match &row.value {
            Some(value) => Ok(GrantEntry { grant: Grant::new(&row.name, value), delegable: row.delegable }),
            None => Err(Nonconforming::new(format!("grants[{index}].value"), "the value is left blank")),
        };
        Ok(TokenRequest {
            label: self.label.clone(),
            subject,
            operator_choice: self.operator_choice.map(|choice| choice.delegable),
            grants: self.grants.iter().enumerate().map(grant).collect::<Result<_, _>>()?,
            directives: self.directives.clone(),
            expires: self.lifetime_seconds.map(|seconds| after("lifetime-seconds", seconds, now)).transpose()?,
        })
    }

    /// Checks these as a template's: a token request's rules hold, except that a value may be blank and blanks of one name may repeat, and the limits hold no date.
    pub fn check_template(&self, now: OffsetDateTime) -> Result<(), Nonconforming> {
        if let Some(limits) = &self.limits {
            limits.check_template(now)?;
        }
        // Each blank is filled with a value that nothing else here has, so that it is never taken for a repeated grant.
        let taken: HashSet<&str> = self.grants.iter().filter_map(|row| row.value.as_deref()).collect();
        let mut free = (0_u64..).map(|number| number.to_string()).filter(|text| !taken.contains(text.as_str()));
        let mut filled = self.clone();
        for row in &mut filled.grants {
            row.value = row.value.take().or_else(|| free.next());
        }
        let subject = Identity::new(Kind::Other, "template").expect("the identity is valid");
        let request = filled.to_request(subject, now)?;
        // Any valid handle does: the operator choice stands for whoever signs.
        token::preview(&request, "kynes", now).map_err(|error| Nonconforming::new(error.field(), error.to_string()))?;
        Ok(())
    }
}

impl Limits {
    fn check_template(&self, now: OffsetDateTime) -> Result<(), Nonconforming> {
        if self.expires_at.is_some() {
            return Err(Nonconforming::new(
                "limits.expires-at",
                "a template's time limit is a duration: give valid-for-seconds, which counts from the voucher's creation",
            ));
        }
        if self.valid_for_seconds.is_none() && self.max_tokens.is_none() {
            return Err(Nonconforming::new("limits", "limits hold valid-for-seconds, max-tokens or both: leave them out for none"));
        }
        if let Some(seconds) = self.valid_for_seconds {
            after("limits.valid-for-seconds", seconds, now)?;
        }
        if self.max_tokens.is_some_and(|tokens| tokens < 1) {
            return Err(Nonconforming::new("limits.max-tokens", "a voucher yields at least 1 token"));
        }
        Ok(())
    }
}

/// The time `seconds` after `now`, for the field that gives that duration. A time ends with the year 9999, which is the last that RFC 3339 can write.
pub fn after(field: &str, seconds: i64, now: OffsetDateTime) -> Result<OffsetDateTime, Nonconforming> {
    if seconds < 1 {
        return Err(Nonconforming::new(field, "a duration is at least 1 second"));
    }
    now.checked_add(Duration::seconds(seconds)).ok_or_else(|| Nonconforming::new(field, "the duration ends after the year 9999"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use time::macros::datetime;

    const NOW: OffsetDateTime = datetime!(2026-12-16 08:00 UTC);

    fn terms(text: Value) -> Terms {
        serde_json::from_value(text).unwrap()
    }

    fn grant(name: &str, value: Option<&str>) -> Value {
        json!({ "name": name, "value": value, "delegable": true })
    }

    #[test]
    fn a_duration_counts_whole_seconds_from_now_and_ends_in_a_year_that_can_be_written() {
        assert_eq!(after("lifetime-seconds", 1, NOW), Ok(datetime!(2026-12-16 08:00:01 UTC)));
        let last = (datetime!(9999-12-31 23:59:59 UTC) - NOW).whole_seconds();
        assert_eq!(after("lifetime-seconds", last, NOW), Ok(datetime!(9999-12-31 23:59:59 UTC)));
        for seconds in [last + 1, i64::MAX, 0, -1, i64::MIN] {
            assert_eq!(after("lifetime-seconds", seconds, NOW).unwrap_err().field, "lifetime-seconds", "{seconds}");
        }
    }

    #[test]
    fn terms_make_a_token_request_once_no_grant_is_blank() {
        let subject = Identity::new(Kind::Other, "x").unwrap();
        let mut release = terms(json!({
            "label": "Release",
            "operator-choice": { "delegable": true },
            "grants": [grant("merge", Some("a")), grant("release", None)],
            "directives": ["Wait for CI"],
            "lifetime-seconds": 3600,
            "limits": { "max-tokens": 5 },
        }));
        assert_eq!(release.to_request(subject.clone(), NOW).unwrap_err().field, "grants[1].value");
        release.grants[1].value = Some("b".to_owned());
        let request = release.to_request(subject.clone(), NOW).unwrap();
        let entry = |name: &str, value: &str| GrantEntry { grant: Grant::new(name, value), delegable: true };
        assert_eq!(
            request,
            TokenRequest {
                label: "Release".to_owned(),
                subject,
                operator_choice: Some(true),
                grants: vec![entry("merge", "a"), entry("release", "b")],
                directives: vec!["Wait for CI".to_owned()],
                expires: Some(datetime!(2026-12-16 09:00 UTC)),
            }
        );
    }

    #[test]
    fn a_blank_is_no_repetition_of_another_or_of_any_value_there_is() {
        let grants = [grant("merge", None), grant("merge", Some("0")), grant("merge", None), grant("merge", Some("1"))];
        let template = terms(json!({ "label": "x", "grants": grants }));
        assert_eq!(template.check_template(NOW), Ok(()));
        let grants = [grant("merge", None), grant("merge", Some("0")), grant("merge", Some("0"))];
        assert_eq!(terms(json!({ "label": "x", "grants": grants })).check_template(NOW).unwrap_err().field, "grants[2]");
    }
}
