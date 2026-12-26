//! What a token states apart from its subject, as templates, vouchers and the requests for them share it, and how its times are counted.
//!
//! Everything here is pure: the time comes in as an argument. What a label, a grant or a directive may hold is the `token` module's to say.

use time::{Duration, OffsetDateTime};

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

/// The last year that RFC 3339 can write.
const LAST_YEAR: i32 = 9999;

/// The time `seconds` after `now`, for the field that gives that duration.
pub fn after(field: &str, seconds: i64, now: OffsetDateTime) -> Result<OffsetDateTime, Nonconforming> {
    if seconds < 1 {
        return Err(Nonconforming::new(field, "a duration is at least 1 second"));
    }
    now.checked_add(Duration::seconds(seconds))
        .filter(|end| end.year() <= LAST_YEAR)
        .ok_or_else(|| Nonconforming::new(field, format!("the duration ends after the year {LAST_YEAR}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn a_duration_counts_whole_seconds_from_now_and_ends_in_a_year_that_can_be_written() {
        let now = datetime!(2026-12-16 08:00 UTC);
        assert_eq!(after("lifetime-seconds", 1, now), Ok(datetime!(2026-12-16 08:00:01 UTC)));
        let last = (datetime!(9999-12-31 23:59:59 UTC) - now).whole_seconds();
        assert_eq!(after("lifetime-seconds", last, now), Ok(datetime!(9999-12-31 23:59:59 UTC)));
        for seconds in [last + 1, i64::MAX, 0, -1, i64::MIN] {
            assert_eq!(after("lifetime-seconds", seconds, now).unwrap_err().field, "lifetime-seconds", "{seconds}");
        }
    }
}
