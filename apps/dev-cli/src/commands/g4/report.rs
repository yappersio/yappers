//! A G4 run's result: one JSON file and one text file of check lines,
//! `PASS|FAIL|INFO <check>: <value>`, named
//! `<machine>-<role>-<scenario>-<time>`. Results hold ids, counts and
//! timings only: never seed words, keys, invite links or message text.

use std::{fs, io, path::Path};

use serde::Serialize;

/// Bumped whenever the result file's shape changes.
pub const RESULT_FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Verdict {
    Pass,
    Fail,
    Info,
}

impl Verdict {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Info => "INFO",
        }
    }

    /// Pass when `holds`, else fail.
    #[must_use]
    pub const fn of(holds: bool) -> Self {
        if holds { Self::Pass } else { Self::Fail }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub verdict: Verdict,
    pub name: &'static str,
    pub value: String,
}

impl Check {
    #[must_use]
    pub fn new(verdict: Verdict, name: &'static str, value: impl Into<String>) -> Self {
        Self {
            verdict,
            name,
            value: value.into(),
        }
    }

    #[must_use]
    pub fn line(&self) -> String {
        format!("{} {}: {}", self.verdict.label(), self.name, self.value)
    }
}

/// Whether `label` names a machine safely inside a file name.
#[must_use]
pub fn valid_label(label: &str) -> bool {
    (1..=32).contains(&label.len())
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// `YYYYMMDDTHHMMSSZ` for a Unix time in seconds.
#[must_use]
pub fn utc_stamp(unix_secs: u64) -> String {
    let days = unix_secs / 86_400;
    let seconds_of_day = unix_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        seconds_of_day / 3_600,
        seconds_of_day % 3_600 / 60,
        seconds_of_day % 60
    )
}

/// The proleptic Gregorian date `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`, for non-negative days).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[must_use]
pub fn result_stem(label: &str, role: &str, scenario: &str, stamp: &str) -> String {
    format!("{label}-{role}-{scenario}-{stamp}")
}

/// Writes `<stem>.json` and `<stem>.txt` under `dir`, both UTF-8 without
/// a byte order mark and with LF line ends.
pub fn write_result<T: Serialize>(
    dir: &Path,
    stem: &str,
    result: &T,
    checks: &[Check],
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut json = serde_json::to_vec_pretty(result).map_err(io::Error::other)?;
    json.push(b'\n');
    fs::write(dir.join(format!("{stem}.json")), json)?;
    let mut text = String::new();
    for check in checks {
        text.push_str(&check.line());
        text.push('\n');
    }
    fs::write(dir.join(format!("{stem}.txt")), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g4_utc_stamp_formats_known_times() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(951_782_400), "20000229T000000Z");
        assert_eq!(utc_stamp(1_700_000_000), "20231114T221320Z");
        assert_eq!(utc_stamp(4_102_444_799), "20991231T235959Z");
    }

    #[test]
    fn g4_labels_are_file_name_safe() {
        assert!(valid_label("win10"));
        assert!(valid_label("mac_m2-home"));
        assert!(!valid_label(""));
        assert!(!valid_label("a/b"));
        assert!(!valid_label("space name"));
        assert!(!valid_label(&"x".repeat(33)));
    }

    #[test]
    fn g4_check_lines_and_stems_follow_the_kit_format() {
        let check = Check::new(Verdict::of(false), "text_loss", "2 of 60");
        assert_eq!(check.line(), "FAIL text_loss: 2 of 60");
        assert_eq!(
            Check::new(Verdict::Info, "path", "direct").line(),
            "INFO path: direct"
        );
        assert_eq!(Verdict::of(true), Verdict::Pass);
        assert_eq!(
            result_stem("win10", "host", "direct", "20260927T101500Z"),
            "win10-host-direct-20260927T101500Z"
        );
    }

    #[test]
    fn g4_write_result_writes_json_and_check_lines() {
        let dir = tempfile::tempdir().unwrap();
        let checks = [
            Check::new(Verdict::Pass, "join", "4 s"),
            Check::new(Verdict::Info, "path", "relay"),
        ];
        write_result(dir.path(), "m-host-direct-x", &checks, &checks).unwrap();
        let text = fs::read_to_string(dir.path().join("m-host-direct-x.txt")).unwrap();
        assert_eq!(text, "PASS join: 4 s\nINFO path: relay\n");
        let json = fs::read(dir.path().join("m-host-direct-x.json")).unwrap();
        assert_ne!(json.first(), Some(&0xef), "no byte order mark");
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value[0]["verdict"], "PASS");
        assert_eq!(value[1]["name"], "path");
    }
}
