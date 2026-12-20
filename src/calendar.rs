//! The single calendar rule for every injected date in the local
//! production flow (SAI-126): strict `AAAA-MM-DD` shape plus real
//! month lengths, leap years included.
//!
//! `request`, `budget`, `authorization` and `processing` each carried
//! a divergent check (shape only in three of them, month 01-12 and
//! day 01-31 in `authorization`), so an impossible date such as
//! `2026-02-31` was accepted by some surfaces and the ledger could
//! record a reservation on a day that does not exist. Every consumer
//! now delegates here; each surface keeps its own error code and path
//! for a rejected date, and the wire format does not change: a valid
//! date still compares lexicographically, which for this fixed-width
//! format is chronological order. Dates stay injected by the caller:
//! nothing here reads the clock. Standard library only, no date
//! dependency.

/// Whether `date` is a real calendar date in strict `AAAA-MM-DD`
/// form: digits and hyphens in their place, month 01-12 and a day
/// that exists in that month of that year (February has 29 days only
/// in leap years: divisible by 4, except centuries not divisible by
/// 400). The year itself is any four digits, so valid historical
/// dates keep their meaning.
pub(crate) fn is_valid_date(date: &str) -> bool {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    // Digits are proven above, so each parse succeeds; the fallback
    // keeps a hypothetical failure on the rejecting side.
    let year: u32 = date[0..4].parse().unwrap_or(0);
    let month: u32 = date[5..7].parse().unwrap_or(0);
    let day: u32 = date[8..10].parse().unwrap_or(0);
    if !(1..=12).contains(&month) {
        return false;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days_in_month = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][(month - 1) as usize];
    (1..=days_in_month).contains(&day)
}

#[cfg(test)]
mod tests {
    use super::is_valid_date;

    #[test]
    fn real_calendar_dates_pass() {
        for date in [
            "2026-01-01",
            "2026-12-31",
            "2024-02-29", // leap year
            "2000-02-29", // century divisible by 400
            "2026-02-28",
            "2026-04-30",
            "2026-01-31",
            "1999-12-31",
        ] {
            assert!(is_valid_date(date), "{date} must be accepted");
        }
    }

    #[test]
    fn impossible_calendar_dates_fail() {
        for date in [
            "2026-02-31",
            "2026-02-29", // 2026 is not a leap year
            "1900-02-29", // century not divisible by 400
            "2026-04-31",
            "2026-06-31",
            "2026-00-01",
            "2026-13-01",
            "2026-01-00",
            "2026-01-32",
            "2026-1-01",
            "2026-01-1",
            "26-01-01",
            "2026/01/01",
            "18/12/2026",
            "abcd-01-01",
            "2026-0a-01",
            "",
        ] {
            assert!(!is_valid_date(date), "{date} must be rejected");
        }
    }
}
