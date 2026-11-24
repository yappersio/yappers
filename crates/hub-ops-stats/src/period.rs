//! UTC day, Monday-based ISO week and calendar-month windows.

use serde::{Deserialize, Serialize};

/// One aggregation period used by a unique sketch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    /// One UTC calendar day.
    Day,
    /// One ISO week, Monday through Sunday.
    Week,
    /// One calendar month.
    Month,
}

/// Milliseconds in one UTC day.
pub const DAY_MS: i64 = 86_400_000;
const WEEK_MS: i64 = 7 * DAY_MS;

/// Start of the UTC day containing `now_ms`.
#[must_use]
pub fn day_start_ms(now_ms: i64) -> i64 {
    now_ms.div_euclid(DAY_MS) * DAY_MS
}

/// Start of the Monday-based ISO week containing `now_ms`.
#[must_use]
pub fn week_start_ms(now_ms: i64) -> i64 {
    let day = now_ms.div_euclid(DAY_MS);
    // 1970-01-01 was a Thursday. Monday is zero, so Thursday is three.
    let weekday = (day + 3).rem_euclid(7);
    (day - weekday) * DAY_MS
}

/// Start of the calendar month containing `now_ms`.
#[must_use]
pub fn month_start_ms(now_ms: i64) -> i64 {
    let day = now_ms.div_euclid(DAY_MS);
    let (year, month, _) = civil_from_days(day);
    days_from_civil(year, month, 1) * DAY_MS
}

/// Half-open `[start, end)` window for a period containing `now_ms`.
#[must_use]
pub fn period_window(period: Period, now_ms: i64) -> (i64, i64) {
    match period {
        Period::Day => {
            let start = day_start_ms(now_ms);
            (start, start + DAY_MS)
        }
        Period::Week => {
            let start = week_start_ms(now_ms);
            (start, start + WEEK_MS)
        }
        Period::Month => {
            let start = month_start_ms(now_ms);
            let day = now_ms.div_euclid(DAY_MS);
            let (year, month, _) = civil_from_days(day);
            let (next_year, next_month) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            (start, days_from_civil(next_year, next_month, 1) * DAY_MS)
        }
    }
}

/// Howard Hinnant's civil-from-days algorithm, with day zero at 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (
        year + i64::from(month <= 2),
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// Howard Hinnant's days-from-civil algorithm.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn ms(year: i64, month: u32, day: u32, hour: u32) -> i64 {
        (days_from_civil(year, month, day) * DAY_MS) + i64::from(hour) * 3_600_000
    }

    #[test]
    fn windows_are_utc_and_weeks_start_on_monday() {
        // 2026-11-24 is a Tuesday.
        let now = ms(2026, 11, 24, 15);
        assert_eq!(day_start_ms(now), ms(2026, 11, 24, 0));
        assert_eq!(week_start_ms(now), ms(2026, 11, 23, 0));
        assert_eq!(month_start_ms(now), ms(2026, 11, 1, 0));
        let (start, end) = period_window(Period::Month, now);
        assert_eq!(start, ms(2026, 11, 1, 0));
        assert_eq!(end, ms(2026, 12, 1, 0));
    }

    #[test]
    fn month_windows_cross_year_boundaries() {
        let december = ms(2026, 12, 31, 23);
        let (start, end) = period_window(Period::Month, december);
        assert_eq!(start, ms(2026, 12, 1, 0));
        assert_eq!(end, ms(2027, 1, 1, 0));
        let leap = ms(2024, 2, 29, 12);
        assert_eq!(month_start_ms(leap), ms(2024, 2, 1, 0));
    }
}
