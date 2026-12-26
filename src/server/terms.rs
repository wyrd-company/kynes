//! What templates, vouchers and the requests for them state about a token, in one form: [`Terms`], a token request without its subject and with a lifetime in place of an expiry, and with the [`Limits`] of a voucher.
//!
//! Everything here is pure: the time comes in as an argument. What a label, a grant or a directive may hold is the `token` module's to say, so terms are checked as the token request they make.

use std::collections::HashSet;
use std::ops::Range;

use serde::{Deserialize, Deserializer, Serialize};
use time::{Duration, OffsetDateTime};

use crate::config::secret::REDACTED;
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

/// What a request that presents a voucher asks for within the voucher's terms. Whatever it does not name stays as the voucher has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Narrowing {
    /// All that the token is to hold, or `None` for every grant of the voucher and its operator choice.
    pub held: Option<Held>,
    /// When the token is to end, or `None` for the voucher's lifetime.
    pub end: Option<End>,
}

/// When a token ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// In UTC, to the second.
    At(OffsetDateTime),
    /// So many seconds after its signing.
    After(i64),
}

/// The operator choice and the grants that a request names. It asks for nothing else.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub operator_choice: Option<OperatorChoice>,
    pub grants: Vec<TermsGrant>,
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
    /// Applies a submission to these terms, returning the fields contributed by the agent. A fixed expiry, when supplied, also replaces the inherited lifetime.
    pub fn fill(
        mut self,
        label: Option<String>,
        choice: Option<OperatorChoice>,
        grants: Vec<TermsGrant>,
        directives: Vec<String>,
        lifetime: Option<i64>,
        has_expiry: bool,
    ) -> (Terms, Vec<String>) {
        let mut supplied = Vec::new();
        if let Some(label) = label {
            self.label = label;
            supplied.push("label".to_owned());
        }
        if lifetime.is_some() || has_expiry {
            self.lifetime_seconds = lifetime;
            supplied.push(if has_expiry { "expires-at" } else { "lifetime-seconds" }.to_owned());
        }
        if self.operator_choice.is_none() && choice.is_some() {
            self.operator_choice = choice;
            supplied.push("operator-choice".to_owned());
        }
        for grant in grants {
            if self.grants.iter().any(|row| row.name == grant.name && row.value.is_some() && row.value == grant.value) {
                continue;
            }
            if let Some(index) = self.grants.iter().position(|row| row.name == grant.name && row.value.is_none()) {
                self.grants[index].value = grant.value;
                supplied.push(format!("grants[{index}].value"));
            } else {
                supplied.push(format!("grants[{}]", self.grants.len()));
                self.grants.push(grant);
            }
        }
        for directive in directives {
            if !self.directives.contains(&directive) {
                supplied.push(format!("directives[{}]", self.directives.len()));
                self.directives.push(directive);
            }
        }
        (self, supplied)
    }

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

impl Terms {
    /// A voucher's terms narrowed to what a request presented at `now` asks for. Asking for anything beyond them is refused. Where an expiry is asked for, the result has no lifetime, because the token ends then instead.
    pub fn narrow(&self, asked: Narrowing, now: OffsetDateTime) -> Result<Terms, Nonconforming> {
        let mut narrowed = self.clone();
        if let Some(Held { operator_choice, grants }) = asked.held {
            let may_delegate = |field: &str, asked: bool, held: bool| {
                if asked && !held {
                    let reason = "the voucher does not let this be passed on: ask for it as not delegable";
                    return Err(Nonconforming::new(format!("{field}.delegable"), reason));
                }
                Ok(())
            };
            if let Some(choice) = operator_choice {
                let held = self
                    .operator_choice
                    .ok_or_else(|| Nonconforming::new("operator-choice", "the voucher does not hold the operator choice"))?;
                may_delegate("operator-choice", choice.delegable, held.delegable)?;
            }
            for (index, row) in grants.iter().enumerate() {
                let field = format!("grants[{index}]");
                let held = self.grants.iter().find(|held| held.name == row.name && held.value == row.value);
                let held = held.ok_or_else(|| Nonconforming::new(&field, "the voucher does not hold this grant"))?;
                may_delegate(&field, row.delegable, held.delegable)?;
            }
            narrowed.operator_choice = operator_choice;
            narrowed.grants = grants;
        }
        if let Some(end) = asked.end {
            let field = match end {
                End::At(_) => "expires-at",
                End::After(_) => "lifetime-seconds",
            };
            if let Some(longest) = self.lifetime_seconds {
                let later = match end {
                    End::At(at) => at > after("lifetime-seconds", longest, now)?,
                    End::After(seconds) => seconds > longest,
                };
                if later {
                    return Err(Nonconforming::new(field, format!("the voucher's tokens last {longest} seconds at most")));
                }
            }
            narrowed.lifetime_seconds = match end {
                End::At(_) => None,
                End::After(seconds) => Some(seconds),
            };
        }
        Ok(narrowed)
    }
}

/// What the text of every voucher starts with, before its secret.
pub const VOUCHER_PREFIX: &str = "kynes-voucher.";

/// How long the secret of a voucher is: 32 bytes in URL-safe base64 without padding.
pub const VOUCHER_SECRET_LENGTH: usize = 43;

/// How much of a secret makes a text a voucher's. Whoever has less of one still has more than 120 bits to guess, and a file name such as `kynes-voucher.txt` is none.
const TELLING_LENGTH: usize = 22;

/// Where `text` holds the text of a voucher, or as much of one as could be completed by guessing. Whatever keeps a voucher out of a place asks this.
///
/// What a voucher starts with has the characters of a secret but for its last one, so one voucher can run into the next. Such a run is one place, up to the end of the last secret in it.
pub fn find_voucher(text: &str) -> Option<Range<usize>> {
    let in_a_secret = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    let mut place: Option<Range<usize>> = None;
    for (at, _) in text.match_indices(VOUCHER_PREFIX) {
        let secret = at + VOUCHER_PREFIX.len();
        let end = secret + text.as_bytes()[secret..].iter().take_while(|byte| in_a_secret(byte)).count();
        match &mut place {
            Some(place) if at < place.end => place.end = end,
            Some(_) => break,
            None if end - secret >= TELLING_LENGTH => place = Some(at..end),
            None => {}
        }
    }
    place
}

/// `text` without the secret of any voucher in it, for whatever is printed or logged.
pub fn without_vouchers(text: &str) -> String {
    let (mut shown, mut rest) = (String::new(), text);
    while let Some(voucher) = find_voucher(rest) {
        shown.push_str(&rest[..voucher.start]);
        shown.push_str(VOUCHER_PREFIX);
        shown.push_str(REDACTED);
        rest = &rest[voucher.end..];
    }
    shown + rest
}

impl Limits {
    /// Checks these as those of a voucher created at `now`, and returns the last moment it can be used, if there is one.
    pub fn check_voucher(&self, now: OffsetDateTime) -> Result<Option<OffsetDateTime>, Nonconforming> {
        self.check_max_tokens()?;
        match (self.expires_at, self.valid_for_seconds) {
            (Some(_), Some(_)) => {
                Err(Nonconforming::new("limits.valid-for-seconds", "give either expires-at or valid-for-seconds, not both"))
            }
            (Some(at), None) if at <= now => Err(Nonconforming::new("limits.expires-at", "the time is not in the future")),
            (Some(at), None) => Ok(Some(at)),
            (None, Some(seconds)) => after("limits.valid-for-seconds", seconds, now).map(Some),
            (None, None) if self.max_tokens.is_none() => Err(Nonconforming::new("limits", NO_LIMIT)),
            (None, None) => Ok(None),
        }
    }

    fn check_max_tokens(&self) -> Result<(), Nonconforming> {
        if self.max_tokens.is_some_and(|tokens| tokens < 1) {
            return Err(Nonconforming::new("limits.max-tokens", "a voucher yields at least 1 token"));
        }
        Ok(())
    }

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
        self.check_max_tokens()
    }
}

/// Why a voucher without a limit is refused.
pub const NO_LIMIT: &str = "a voucher has a time limit, a number of tokens or both: give expires-at or valid-for-seconds, or max-tokens";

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

    fn voucher() -> Terms {
        terms(json!({
            "label": "Release",
            "operator-choice": { "delegable": true },
            "grants": [grant("merge", Some("a")), { "name": "release", "value": "a", "delegable": false }],
            "directives": ["Wait for CI"],
            "lifetime-seconds": 3600,
            "limits": { "max-tokens": 5 },
        }))
    }

    /// What a token on `terms` holds, with a `*` after what may be passed on.
    fn holds(terms: &Terms) -> Vec<String> {
        let mark = |delegable| if delegable { "*" } else { "" };
        let choice = terms.operator_choice.iter().map(|choice| format!("choice{}", mark(choice.delegable)));
        choice
            .chain(terms.grants.iter().map(|row| format!("{}={}{}", row.name, row.value.as_deref().unwrap_or("?"), mark(row.delegable))))
            .collect()
    }

    /// Every pair of what is held and what is asked for, so that no combination of flags, names and values is left out.
    #[test]
    fn a_narrowed_voucher_holds_exactly_what_is_named_and_never_more_than_it_did() {
        let voucher = voucher();
        assert_eq!(voucher.narrow(Narrowing::default(), NOW), Ok(voucher.clone()), "naming nothing keeps all");
        let choices = [None, Some(false), Some(true)].map(|choice| choice.map(|delegable| OperatorChoice { delegable }));
        let row = |name: &str, value: &str, delegable| TermsGrant { name: name.to_owned(), value: Some(value.to_owned()), delegable };
        let mut rows = vec![None];
        for name in ["merge", "release", "Merge", "deploy", "operator", ""] {
            for value in ["a", "b", "a ", "A", ""] {
                rows.extend([false, true].map(|delegable| Some(row(name, value, delegable))));
            }
        }
        let allowed = ["merge=a", "merge=a*", "release=a"];
        for without_choice in [false, true] {
            let mut voucher = voucher.clone();
            if without_choice {
                voucher.operator_choice = None;
            }
            for operator_choice in choices {
                for (first, second) in rows.iter().flat_map(|first| rows.iter().map(move |second| (first, second))) {
                    let grants: Vec<TermsGrant> = [first, second].into_iter().flatten().cloned().collect();
                    let held = Held { operator_choice, grants };
                    let asked = Terms { operator_choice, grants: held.grants.clone(), ..voucher.clone() };
                    let within = (operator_choice.is_none() || !without_choice)
                        && holds(&asked).iter().all(|held| held.starts_with("choice") || allowed.contains(&held.as_str()));
                    let narrowed = voucher.narrow(Narrowing { held: Some(held), ..Default::default() }, NOW);
                    match narrowed {
                        Ok(narrowed) => assert!(within && narrowed == asked, "{:?}", holds(&asked)),
                        Err(error) => assert!(!within, "{:?}: {error:?}", holds(&asked)),
                    }
                }
            }
        }
        // A choice that may not be passed on is not asked for as one that may.
        let voucher = Terms { operator_choice: Some(OperatorChoice { delegable: false }), ..voucher };
        let asked = |delegable| Held { operator_choice: Some(OperatorChoice { delegable }), grants: Vec::new() };
        assert!(voucher.narrow(Narrowing { held: Some(asked(false)), ..Default::default() }, NOW).is_ok());
        let refused = voucher.narrow(Narrowing { held: Some(asked(true)), ..Default::default() }, NOW).unwrap_err();
        assert_eq!(refused.field, "operator-choice.delegable");
    }

    #[test]
    fn a_narrowed_voucher_never_ends_a_token_later_than_its_lifetime_does() {
        let lifetime = |seconds| Narrowing { end: Some(End::After(seconds)), ..Default::default() };
        let expiry = |at| Narrowing { end: Some(End::At(at)), ..Default::default() };
        let voucher = voucher();
        for seconds in [1, 3599, 3600] {
            assert_eq!(voucher.narrow(lifetime(seconds), NOW).unwrap().lifetime_seconds, Some(seconds));
        }
        assert_eq!(voucher.narrow(lifetime(3601), NOW).unwrap_err().field, "lifetime-seconds");
        for at in [datetime!(2026-12-16 08:00:01 UTC), datetime!(2026-12-16 09:00 UTC)] {
            assert_eq!(voucher.narrow(expiry(at), NOW).unwrap().lifetime_seconds, None, "the expiry ends it instead");
        }
        assert_eq!(voucher.narrow(expiry(datetime!(2026-12-16 09:00:01 UTC)), NOW).unwrap_err().field, "expires-at");
        // Any end is earlier than none.
        let endless = Terms { lifetime_seconds: None, ..voucher };
        assert_eq!(endless.narrow(lifetime(i64::MAX), NOW).unwrap().lifetime_seconds, Some(i64::MAX));
        assert_eq!(endless.narrow(expiry(datetime!(9999-12-31 23:59:59 UTC)), NOW).unwrap().lifetime_seconds, None);
    }

    #[test]
    fn a_voucher_has_a_limit_and_at_most_one_of_them_is_a_time() {
        let limits = |text: Value| serde_json::from_value::<Limits>(text).unwrap().check_voucher(NOW).map_err(|error| error.field);
        let hour = datetime!(2026-12-16 09:00 UTC);
        assert_eq!(limits(json!({ "max-tokens": 1 })), Ok(None));
        assert_eq!(limits(json!({ "valid-for-seconds": 3600 })), Ok(Some(hour)));
        assert_eq!(limits(json!({ "expires-at": "2026-12-16T09:00:00Z", "max-tokens": 1 })), Ok(Some(hour)));
        for (refused, field) in [
            (json!({}), "limits"),
            (json!({ "expires-at": null, "valid-for-seconds": null, "max-tokens": null }), "limits"),
            (json!({ "max-tokens": 0 }), "limits.max-tokens"),
            (json!({ "valid-for-seconds": 60, "max-tokens": -1 }), "limits.max-tokens"),
            (json!({ "valid-for-seconds": 0 }), "limits.valid-for-seconds"),
            (json!({ "valid-for-seconds": i64::MAX }), "limits.valid-for-seconds"),
            (json!({ "expires-at": "2026-12-16T08:00:00Z" }), "limits.expires-at"),
            (json!({ "expires-at": "2026-12-16T09:00:00Z", "valid-for-seconds": 3600 }), "limits.valid-for-seconds"),
        ] {
            assert_eq!(limits(refused.clone()), Err(field.to_owned()), "{refused}");
        }
    }

    #[test]
    fn submissions_fill_first_blanks_preserve_template_flags_and_record_origin() {
        let row = |name: &str, value: Option<&str>, delegable: bool| TermsGrant {
            name: name.to_owned(),
            value: value.map(str::to_owned),
            delegable,
        };
        let template = Terms {
            grants: vec![
                row("merge", None, false),
                row("merge", Some("known"), true),
                row("merge", None, true),
                row("merge", None, false),
                row("release", None, false),
            ],
            ..terms(json!({
                "label": "Release", "operator-choice": {"delegable": false},
                "directives": ["Review CI"], "lifetime-seconds": 3600,
                "limits": { "max-tokens": 2 }
            }))
        };
        let (filled, supplied) = template.clone().fill(
            Some("Release Kynes".to_owned()),
            Some(OperatorChoice { delegable: true }),
            vec![
                row("merge", Some("known"), false),
                row("merge", Some("first"), true),
                row("merge", Some("second"), false),
                row("merge", Some("Known"), true),
                row("audit", Some("production"), true),
            ],
            vec!["Review CI".to_owned(), "Notify the operator".to_owned()],
            Some(1800),
            false,
        );
        assert_eq!(
            filled,
            Terms {
                label: "Release Kynes".to_owned(),
                grants: vec![
                    row("merge", Some("first"), false),
                    row("merge", Some("known"), true),
                    row("merge", Some("second"), true),
                    row("merge", Some("Known"), false),
                    row("release", None, false),
                    row("audit", Some("production"), true),
                ],
                directives: vec!["Review CI".to_owned(), "Notify the operator".to_owned()],
                lifetime_seconds: Some(1800),
                ..template.clone()
            }
        );
        assert_eq!(
            supplied,
            ["label", "lifetime-seconds", "grants[0].value", "grants[2].value", "grants[3].value", "grants[5]", "directives[1]",]
        );
        assert_eq!(template.clone().fill(None, None, vec![], vec![], None, false), (template.clone(), vec![]));
        let (fixed, supplied) = template.fill(None, None, vec![], vec![], None, true);
        assert_eq!(fixed.lifetime_seconds, None);
        assert_eq!(supplied, ["expires-at"]);

        let choice = Some(OperatorChoice { delegable: true });
        let (filled, supplied) = terms(json!({ "label": "Release" })).fill(None, choice, vec![], vec![], None, false);
        assert_eq!(filled.lifetime_seconds, None);
        assert_eq!(filled.operator_choice, choice);
        assert_eq!(supplied, ["operator-choice"]);
    }

    #[test]
    fn a_voucher_is_found_wherever_enough_of_its_secret_follows_what_it_starts_with() {
        let secret = &"Ab3-_".repeat(9)[..43];
        let voucher = format!("kynes-voucher.{secret}");
        for (text, found) in [
            (voucher.clone(), Some(0..57)),
            (format!("use '{voucher}' please"), Some(5..62)),
            (format!("kynes-voucher.kynes-voucher.{secret}"), Some(14..71)),
            (format!("kynes-voucher.{secret}more"), Some(0..61)),
            // One that runs into another, which may be cut short, is one place with it. One after it is not.
            (format!("{voucher}{voucher} and {voucher}"), Some(0..114)),
            (format!("{}{voucher}", &voucher[..14 + 22]), Some(0..93)),
            (format!("{voucher}{}", &voucher[..14 + 5]), Some(0..76)),
            (format!("{}{voucher}", &voucher[..14 + 5]), Some(19..76)),
            // Cut short, for as long as the rest could be guessed.
            (voucher[..14 + 42].to_owned(), Some(0..56)),
            (voucher[..14 + 22].to_owned(), Some(0..36)),
            (voucher[..14 + 21].to_owned(), None),
            ("kynes-voucher.txt".to_owned(), None),
            ("a voucher is written kynes-voucher.<secret>".to_owned(), None),
            (format!("kynes-voucher. {secret}"), None),
            (format!("kynes.alice.{secret}"), None),
            (secret.to_owned(), None),
            (String::new(), None),
        ] {
            assert_eq!(find_voucher(&text), found, "{text}");
        }
    }

    #[test]
    fn a_message_keeps_everything_but_the_secret() {
        let secret = &"Ab3-_".repeat(9)[..43];
        for (said, shown) in [
            ("no voucher here".to_owned(), "no voucher here"),
            (format!("'kynes-voucher.{secret}' is not it"), "'kynes-voucher.<redacted>' is not it"),
            (
                format!("{{\"a\":\"kynes-voucher.{secret}\",\"b\":\"kynes-voucher.{secret}\"}}"),
                "{\"a\":\"kynes-voucher.<redacted>\",\"b\":\"kynes-voucher.<redacted>\"}",
            ),
            (format!("kynes-voucher.{secret}kynes-voucher.{secret}."), "kynes-voucher.<redacted>."),
            ("cannot read kynes-voucher.txt".to_owned(), "cannot read kynes-voucher.txt"),
            ("one is `kynes-voucher.` and more".to_owned(), "one is `kynes-voucher.` and more"),
        ] {
            assert_eq!(without_vouchers(&said), shown);
        }
    }

    /// Every text of up to five parts: what a voucher starts with, whole and in part, secrets whole and cut short, and what can stand between them. Each secret is its own, so whatever is left of one shows which it was.
    #[test]
    fn nothing_that_is_left_of_a_text_holds_a_voucher_or_the_secret_of_one() {
        const PARTS: usize = 8;
        let part = |kind: usize, place: usize| {
            let own = ["0Aa_", "1Bb-", "2Cc_", "3Dd-", "4Ee_"][place].repeat(11);
            match kind {
                0 => VOUCHER_PREFIX.to_owned(),
                1 => VOUCHER_PREFIX[..VOUCHER_PREFIX.len() - 1].to_owned(),
                2 => own[..43].to_owned(),
                3 => own[..TELLING_LENGTH].to_owned(),
                4 => own[..TELLING_LENGTH - 1].to_owned(),
                5 => " ".to_owned(),
                6 => ".".to_owned(),
                _ => REDACTED.to_owned(),
            }
        };
        let mut hid = 0;
        for length in 1..=5 {
            for number in 0..PARTS.pow(length) {
                let kinds: Vec<usize> = (0..length).map(|place| number / PARTS.pow(place) % PARTS).collect();
                let parts: Vec<String> = kinds.iter().enumerate().map(|(place, kind)| part(*kind, place)).collect();
                let text = parts.concat();
                let left = without_vouchers(&text);
                assert_eq!(find_voucher(&left), None, "{text}: {left}");
                // Whichever secret follows what a voucher starts with, at once or after other characters of a secret, is gone when they are enough together.
                let mut run: Option<Vec<usize>> = None;
                for place in 0..=parts.len() {
                    let goes_on = kinds.get(place).is_some_and(|kind| (1..=4).contains(kind));
                    if goes_on {
                        run.iter_mut().for_each(|run| run.push(place));
                        continue;
                    }
                    let ended = run.take().unwrap_or_default();
                    if ended.iter().map(|place| parts[*place].len()).sum::<usize>() >= TELLING_LENGTH {
                        for secret in ended.into_iter().filter(|place| kinds[*place] != 1) {
                            assert!(!left.contains(&parts[secret]), "{text}: {left}");
                            hid += 1;
                        }
                    }
                    // A part of what a voucher starts with and a dot make a whole one.
                    let whole = kinds.get(place) == Some(&0) || (kinds.get(place) == Some(&6) && place > 0 && kinds[place - 1] == 1);
                    run = whole.then(Vec::new);
                }
            }
        }
        assert!(hid > 5_000, "{hid}");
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
