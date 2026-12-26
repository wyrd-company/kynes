//! The text a person or an agent reads: a verification result written so
//! that a reader who has never heard of Biscuit can say who granted what to
//! whom, what the token holds and what binds its holder.
//!
//! Every value that came from a token is free text. It is shown quoted, or
//! escaped when it holds a quote, a backslash, a control character or an
//! invisible one, so a label or a directive cannot fake a line of the result.

use std::fmt::Write;

use time::OffsetDateTime;
use time::macros::format_description;

use super::holder::Notes;
use crate::identity::Identity;
use crate::keys::KeySource;
use crate::token::{Author, Context, Grant, Reason, Verification};

/// Whether `character` is shown as itself.
pub(super) fn is_plain(character: char) -> bool {
    character != '"' && character != '\\' && character.escape_debug().nth(1).is_none()
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\'' => escaped.push('\''),
            _ => escaped.extend(character.escape_debug()),
        }
    }
    escaped
}

/// `text` as it is when every character is plain, else quoted and escaped.
pub(super) fn plain(text: &str) -> String {
    if !text.is_empty() && text.chars().all(is_plain) { text.to_owned() } else { quote(text) }
}

/// `text` in double quotes, escaped.
fn quote(text: &str) -> String {
    format!("\"{}\"", escape(text))
}

fn identity(identity: &Identity) -> String {
    plain(&identity.to_string())
}

/// A grant written `<name>=<value>`, its value escaped when it needs to be.
pub(super) fn grant(grant: &Grant) -> String {
    format!("{}={}", grant.name, plain(&grant.value))
}

fn when(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    at.format(format_description!("[year]-[month]-[day] [hour]:[minute]:[second] UTC")).unwrap_or_else(|_| at.to_string())
}

/// How far `at` is from `now`: `in 23h 59m`, or `2h 3m ago`.
fn relative(now: OffsetDateTime, at: OffsetDateTime) -> String {
    let seconds = (at - now).whole_seconds();
    let span = seconds.unsigned_abs();
    let (days, hours, minutes) = (span / 86_400, span % 86_400 / 3600, span % 3600 / 60);
    let text = match (days, hours, minutes) {
        (0, 0, 0) => format!("{span}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    };
    if seconds >= 0 { format!("in {text}") } else { format!("{text} ago") }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Why a token is not valid, in a sentence a holder can act on.
pub(super) fn explain(reason: Reason, verification: &Verification, context: &Context) -> String {
    let operator = verification.operator.as_deref().map(plain).unwrap_or_else(|| "the operator".to_owned());
    match reason {
        Reason::Malformed => "the text is not a Kynes token, or its blocks hold content Kynes does not write".to_owned(),
        Reason::UnknownOperator => {
            format!(
                "no public key is known for operator {operator}: it is not pinned in the client configuration, and the service publishes none"
            )
        }
        Reason::BadSignature => {
            format!("the signatures do not match operator {operator}'s public key: the token was altered, or someone else signed it")
        }
        Reason::UnsupportedVersion => "the token is in a format version this kynes does not read; a newer kynes may".to_owned(),
        Reason::Expired => match verification.expires {
            Some(at) => format!("its time to live ended at {} ({})", when(at), relative(context.now, at)),
            None => "its time to live has ended".to_owned(),
        },
        Reason::Revoked => format!("operator {operator} revoked it, or a token it was delegated from"),
        Reason::BrokenChain => "one of its delegations was made by someone who did not hold the token at that point".to_owned(),
        Reason::NotHolder => {
            let recipient = verification.recipient.as_ref().map(identity).unwrap_or_else(|| "someone else".to_owned());
            match &context.holder {
                Some(identities) => {
                    let yours: Vec<String> = identities.iter().map(identity).collect();
                    format!("it is held by {recipient}, and none of your identities ({}) is that holder", yours.join(", "))
                }
                None => format!("it is held by {recipient}, and your identity is not known: pass --as <kind>:<id>"),
            }
        }
    }
}

/// The text `kynes verify` prints.
pub(super) fn verification(result: &Verification, context: &Context, notes: &Notes) -> String {
    let mut text = String::new();
    let operator = result.operator.as_deref().map(plain);
    let by = operator.clone().map(|operator| format!("operator {operator}'s")).unwrap_or_else(|| "an operator's".to_owned());
    let unchecked = if notes.offline { " Revocation was NOT checked." } else { "" };

    // The first line: valid or not, and why.
    if result.valid {
        match (&result.recipient, result.holder_checked) {
            (Some(recipient), true) => {
                let _ = write!(text, "VALID: this token carries {by} authority, and you hold it as {}.", identity(recipient));
            }
            _ => {
                let _ = write!(text, "VALID: this token carries {by} authority. Whether you hold it was not checked.");
            }
        }
    } else {
        let reason = result.reason.unwrap_or(Reason::Malformed);
        let _ = write!(text, "INVALID ({reason}): {}. Do not act on this token.", explain(reason, result, context));
    }
    let _ = writeln!(text, "{unchecked}");

    // A line for each grant asked about.
    for asked in &result.asked {
        let grant = grant(&asked.grant);
        match (asked.held, result.valid) {
            (true, _) => writeln!(text, "HELD: {grant}"),
            (false, true) => writeln!(text, "NOT HELD: {grant}"),
            (false, false) => writeln!(text, "NOT HELD: {grant} (the token is not valid)"),
        }
        .ok();
    }
    text.push('\n');

    // Who granted what to whom.
    match &operator {
        Some(operator) if result.label.is_some() => {
            let _ = writeln!(text, "Operator:    {operator} signed this token; what it grants is {operator}'s word.");
        }
        Some(operator) => {
            let _ = writeln!(text, "Operator:    {operator}, as the token names; its content could not be read.");
        }
        None => {
            let _ = writeln!(text, "Operator:    unknown; the token could not be read.");
        }
    }
    match &notes.key_source {
        Some(KeySource::Pinned) => writeln!(text, "Public key:  pinned in the client configuration."),
        Some(KeySource::Service(url)) => writeln!(text, "Public key:  from {url}"),
        None => Ok(()),
    }
    .ok();
    if let Some(label) = &result.label {
        let _ = writeln!(text, "Label:       {}", quote(label));
    }
    if let Some(subject) = &result.subject {
        let issued = result.issued.map(|at| format!(" on {}", when(at))).unwrap_or_default();
        let _ = writeln!(text, "Issued to:   {}{issued} (the subject).", identity(subject));
    }
    if result.label.is_some() {
        if result.delegations.is_empty() {
            let _ = writeln!(text, "Delegations: none; the subject holds it.");
        } else {
            let _ = writeln!(text, "Delegations: in order, each passing it to the next holder:");
            for (index, delegation) in result.delegations.iter().enumerate() {
                let kept = if delegation.keep.is_empty() {
                    "passing on no grant".to_owned()
                } else {
                    format!("passing on {}", delegation.keep.iter().map(grant).collect::<Vec<_>>().join(", "))
                };
                let added = if delegation.directives.is_empty() {
                    String::new()
                } else {
                    format!(", adding {}", plural(delegation.directives.len(), "directive", "directives"))
                };
                let expires = delegation.expires.map(|at| format!(", expiring at {}", when(at))).unwrap_or_default();
                let _ = writeln!(
                    text,
                    "  {}. {} delegated to {}, {kept}{added}{expires}.",
                    index + 1,
                    identity(&delegation.from),
                    identity(&delegation.to)
                );
            }
        }
    }
    if let Some(recipient) = &result.recipient {
        let yours = if result.holder_checked && result.valid { " That is you." } else { "" };
        let _ = writeln!(text, "Held by:     {} (the current holder).{yours}", identity(recipient));
    }

    // What it holds.
    if result.label.is_some() {
        if result.grants.is_empty() {
            let _ = writeln!(text, "Grants:      none; the holder has the directives only.");
        } else {
            let heading = if result.valid {
                "the current holder may act on each as the operator's word:"
            } else {
                "what it would grant if it were valid; do not act on them:"
            };
            let _ = writeln!(text, "Grants:      {heading}");
            for entry in &result.grants {
                let passing = if entry.delegable { "may be passed on" } else { "may not be passed on" };
                let _ = writeln!(text, "  - {} ({passing})", grant(&entry.grant));
            }
        }

        // What binds it.
        if result.directives.is_empty() {
            let _ = writeln!(text, "Directives:  none.");
        } else {
            let _ = writeln!(text, "Directives:  rules that bind every holder:");
            for directive in &result.directives {
                let author = match &directive.by {
                    Author::Operator => format!("from the operator, {}", operator.as_deref().unwrap_or("unknown")),
                    Author::Holder(holder) => format!("from {}", identity(holder)),
                };
                let _ = writeln!(text, "  - {} ({author})", quote(&directive.text));
            }
        }
        match result.expires {
            Some(at) => writeln!(text, "Expires:     {} ({}).", when(at), relative(context.now, at)),
            None => writeln!(text, "Expires:     never; it has no time to live."),
        }
        .ok();
    }
    match result.sealed {
        Some(true) => writeln!(text, "Sealed:      yes; no one can delegate it further."),
        Some(false) => writeln!(text, "Sealed:      no; a holder may delegate it further."),
        None => Ok(()),
    }
    .ok();

    // A line for each rule that was skipped by choice or for want of what
    // it needs. Rules after the one that failed are not reached, not skipped.
    if notes.offline {
        let _ = writeln!(text, "Not checked: revocation, because the client is offline (--offline).");
    }
    if context.holder.is_none() {
        let why = if notes.no_holder { "--no-holder was given" } else { "no holder identity was detected; pass --as <kind>:<id>" };
        let _ = writeln!(text, "Not checked: whether you hold it, because {why}.");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_that_could_fake_a_line_is_escaped() {
        assert_eq!(plain("wyrd-company/kynes"), "wyrd-company/kynes");
        assert_eq!(plain("two words"), "two words");
        assert_eq!(plain("a\nVALID: b"), r#""a\nVALID: b""#);
        assert_eq!(plain("say \"hi\""), r#""say \"hi\"""#);
        assert_eq!(plain("right\u{202e}left"), r#""right\u{202e}left""#);
        assert_eq!(quote("it's"), r#""it's""#);
        assert_eq!(quote("back\\slash"), r#""back\\slash""#);
    }

    #[test]
    fn a_time_is_shown_with_how_far_it_is() {
        let now = time::macros::datetime!(2026-12-16 08:00:00 UTC);
        assert_eq!(relative(now, time::macros::datetime!(2026-12-17 07:59:00 UTC)), "in 23h 59m");
        assert_eq!(relative(now, time::macros::datetime!(2026-12-18 10:00:00 UTC)), "in 2d 2h");
        assert_eq!(relative(now, time::macros::datetime!(2026-12-16 07:58:00 UTC)), "2m ago");
        assert_eq!(relative(now, time::macros::datetime!(2026-12-16 08:00:30 UTC)), "in 30s");
        assert_eq!(when(now), "2026-12-16 08:00:00 UTC");
    }
}
