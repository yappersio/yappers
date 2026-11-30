//! A bot's scheduled jobs (`schedule_set`, `schedule_declare`, `schedule_remove`,
//! `schedule_list`, `tick_done`): the host keeps the schedules and delivers a `tick` event when
//! one is due, so a script needs no timers of its own and a restart loses nothing.
//!
//! - **Kept by the host:** sealed in the account folder beside the kv store, with each job's
//!   next due time, last run and last result; a restart (of the script or the server) keeps them.
//! - **Bounded:** at most [`MAX_JOBS`] jobs per bot (a polite `quota` refusal past it; removing
//!   one frees its slot), at least [`MIN_INTERVAL_MS`] between runs.
//! - **No overlap:** a tick is not delivered while the job's previous tick is unanswered. The
//!   script answers with `tick_done`; an answer that never comes is given up after
//!   [`TICK_TIMEOUT_MS`] (`timed_out`), and a script that stops or restarts ends its open ticks
//!   (`interrupted`). A job is never stuck.
//! - **Missed runs:** due times that passed while the script was down or the previous tick ran
//!   follow the job's policy: `skip` (the default) drops them, `once` runs one tick for them,
//!   `all` runs each (at most [`MAX_CATCHUP`]). Every tick carries how many due times it stands
//!   for beyond its own (`missed`).
//! - **Clocks:** due times are wall-clock times; a clock moved forward makes missed runs, a
//!   clock moved back moves the next due time back with it (a run may repeat). The timeout of an
//!   open tick runs on the monotonic clock, so no clock change keeps a job waiting.
//! - **Time zones:** UTC or a fixed offset (`+03:00`). The workspace has no time zone database
//!   crate, so named zones and daylight saving are not followed.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
};

pub const DOCUMENT: &str = "bot-schedules";
/// Bound (per bot, the script's own jobs; freed by `schedule_remove`): jobs a bot keeps.
pub const MAX_JOBS: usize = 64;
/// The shortest interval between two runs of one job.
pub const MIN_INTERVAL_MS: u64 = 60_000;
/// The longest `every` interval (a year and a day).
pub const MAX_INTERVAL_MS: u64 = 366 * DAY_MS;
/// With `skip`, a due time older than this when it is looked at is missed, not run.
pub const LATE_MS: u64 = 60_000;
/// Bound (per job, in memory while catching up; freed as ticks are answered): with `all`, at
/// most this many missed runs are delivered; older ones are only counted.
pub const MAX_CATCHUP: usize = 100;
/// Missed runs are counted up to this many (a cron job's are walked up to it, never more).
pub const MAX_COUNTED: u64 = 1_000;
/// An unanswered tick is given up after this long (monotonic).
pub const TICK_TIMEOUT_MS: u64 = 10 * 60_000;
/// Bound (per job, the script's own text; freed with the job): the longest job name, cron
/// expression, interval and time zone, in bytes, so a job's stored row stays small.
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_CRON_BYTES: usize = 128;
pub const MAX_EVERY_BYTES: usize = 32;
pub const MAX_TZ_BYTES: usize = 16;
/// The longest error text a `tick_done` keeps.
const MAX_ERROR_CHARS: usize = 200;
/// The furthest a cron expression's next run is looked for (a Feb 29 recurs within 8 years).
const MAX_SEARCH_DAYS: i64 = 366 * 9;
const MINUTE_MS: i64 = 60_000;
const DAY_MS: u64 = 86_400_000;
/// The largest fixed offset a time zone may name (UTC-14:00 to UTC+14:00).
const MAX_OFFSET_MINUTES: i32 = 14 * 60;

/// A refused schedule request.
#[derive(Debug, PartialEq, Eq)]
pub enum ScheduleError {
    Invalid(String),
    /// [`MAX_JOBS`] reached.
    Quota,
}

/// What happens to due times that passed without a tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missed {
    #[default]
    Skip,
    Once,
    All,
}

impl Missed {
    fn parse(text: &str) -> Result<Self, ScheduleError> {
        match text {
            "skip" => Ok(Self::Skip),
            "once" => Ok(Self::Once),
            "all" => Ok(Self::All),
            _ => Err(ScheduleError::Invalid(format!(
                "missed must be skip, once or all, not {text}"
            ))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Once => "once",
            Self::All => "all",
        }
    }
}

/// When a job runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// Every `ms`, aligned to the epoch in the job's time zone (`1d` runs at its midnight).
    Every { ms: u64, text: String },
    /// A five-field cron expression.
    Cron { expr: String },
}

/// One job as the script declared it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub name: String,
    pub when: When,
    /// The time zone's fixed offset from UTC, in minutes.
    #[serde(default)]
    pub offset_minutes: i32,
    #[serde(default)]
    pub missed: Missed,
}

impl JobSpec {
    /// Reads a request body: `{name, every | cron, tz?, missed?}`.
    pub fn parse(body: &Value) -> Result<Self, ScheduleError> {
        let name = body["name"]
            .as_str()
            .ok_or_else(|| ScheduleError::Invalid("name is required".into()))?;
        if !valid_job_name(name) {
            return Err(ScheduleError::Invalid(format!(
                "a job name is 1-{MAX_NAME_BYTES} bytes of letters, digits, _ - . and :"
            )));
        }
        let too_long = |field: &str, text: Option<&str>, max: usize| {
            if text.is_some_and(|text| text.len() > max) {
                Err(ScheduleError::Invalid(format!(
                    "{field} is at most {max} bytes"
                )))
            } else {
                Ok(())
            }
        };
        too_long("every", body["every"].as_str(), MAX_EVERY_BYTES)?;
        too_long("cron", body["cron"].as_str(), MAX_CRON_BYTES)?;
        too_long("tz", body["tz"].as_str(), MAX_TZ_BYTES)?;
        let when = match (body["every"].as_str(), body["cron"].as_str()) {
            (Some(every), None) => When::Every {
                ms: parse_interval(every)?,
                text: every.to_owned(),
            },
            (None, Some(expr)) => {
                Cron::parse(expr)?;
                When::Cron {
                    expr: expr.trim().to_owned(),
                }
            }
            _ => {
                return Err(ScheduleError::Invalid(
                    "a job names exactly one of every and cron".into(),
                ));
            }
        };
        let offset_minutes = match body.get("tz") {
            None | Some(Value::Null) => 0,
            Some(Value::String(tz)) => parse_offset(tz)?,
            Some(_) => return Err(ScheduleError::Invalid("tz must be a string".into())),
        };
        let missed = match body.get("missed") {
            None | Some(Value::Null) => Missed::Skip,
            Some(Value::String(missed)) => Missed::parse(missed)?,
            Some(_) => return Err(ScheduleError::Invalid("missed must be a string".into())),
        };
        let spec = Self {
            name: name.to_owned(),
            when,
            offset_minutes,
            missed,
        };
        if spec.timing()?.next_after(now_floor()).is_none() {
            return Err(ScheduleError::Invalid(
                "this schedule never runs".to_owned(),
            ));
        }
        Ok(spec)
    }

    fn timing(&self) -> Result<Timing, ScheduleError> {
        let offset_ms = i64::from(self.offset_minutes) * MINUTE_MS;
        Ok(match &self.when {
            When::Every { ms, .. } => Timing::Every { ms: *ms, offset_ms },
            When::Cron { expr } => Timing::Cron {
                cron: Cron::parse(expr)?,
                offset_ms,
            },
        })
    }
}

/// A reference instant for "does this ever run" (any time works; the search is relative).
fn now_floor() -> u64 {
    crate::events::now_ms()
}

pub fn valid_job_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// `90s`, `5m`, `1h30m`, `2d`: at least a minute, at most [`MAX_INTERVAL_MS`].
pub fn parse_interval(text: &str) -> Result<u64, ScheduleError> {
    let invalid = || ScheduleError::Invalid(format!("every is like 5m, 1h30m or 1d, not {text:?}"));
    let mut total: u64 = 0;
    let mut digits = String::new();
    let mut parts = 0;
    for c in text.trim().chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let unit = match c {
            's' => 1_000,
            'm' => MINUTE_MS as u64,
            'h' => 3_600_000,
            'd' => DAY_MS,
            _ => return Err(invalid()),
        };
        let n: u64 = digits.parse().map_err(|_| invalid())?;
        digits.clear();
        parts += 1;
        total = n
            .checked_mul(unit)
            .and_then(|ms| total.checked_add(ms))
            .ok_or_else(invalid)?;
    }
    if !digits.is_empty() || parts == 0 {
        return Err(invalid());
    }
    if total < MIN_INTERVAL_MS {
        return Err(ScheduleError::Invalid(
            "a job runs at most once a minute".into(),
        ));
    }
    if total > MAX_INTERVAL_MS {
        return Err(ScheduleError::Invalid(
            "every is at most 366 days; use cron for longer".into(),
        ));
    }
    Ok(total)
}

/// `UTC`, `Z`, `+03:00`, `-0530`, `+3`: a fixed offset in minutes. Named zones are refused.
pub fn parse_offset(text: &str) -> Result<i32, ScheduleError> {
    let text = text.trim();
    if matches!(text, "UTC" | "utc" | "Z" | "GMT" | "+00:00" | "") {
        return Ok(0);
    }
    let invalid = || {
        ScheduleError::Invalid(format!(
            "tz is UTC or a fixed offset like +03:00 (named zones are not supported), not {text:?}"
        ))
    };
    let text = text
        .strip_prefix("UTC")
        .or_else(|| text.strip_prefix("GMT"))
        .unwrap_or(text);
    let (sign, rest) = match text.as_bytes().first() {
        Some(b'+') => (1, &text[1..]),
        Some(b'-') => (-1, &text[1..]),
        _ => return Err(invalid()),
    };
    let (hours, minutes) = match rest.split_once(':') {
        Some((h, m)) => (h, m),
        None if rest.len() == 4 => rest.split_at(2),
        None => (rest, "0"),
    };
    let hours: i32 = hours.parse().map_err(|_| invalid())?;
    let minutes: i32 = minutes.parse().map_err(|_| invalid())?;
    if !(0..60).contains(&minutes) {
        return Err(invalid());
    }
    let total = hours * 60 + minutes;
    if total > MAX_OFFSET_MINUTES || hours < 0 {
        return Err(invalid());
    }
    Ok(sign * total)
}

/// A parsed five-field cron expression: minute, hour, day of month, month, day of week.
/// Fields take `*`, numbers, lists (`1,15`), ranges (`1-5`) and steps (`*/15`, `0-30/10`); day
/// of week is 0-7 (0 and 7 are Sunday). As in Vixie cron, when both day fields are restricted a
/// day matching either runs. `@hourly`, `@daily`, `@weekly`, `@monthly` and `@yearly` are
/// accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
}

fn field(text: &str, min: u32, max: u32, name: &str) -> Result<(u64, bool), ScheduleError> {
    let invalid = || ScheduleError::Invalid(format!("cron {name} field {text:?} is not valid"));
    let mut bits = 0_u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step.parse().map_err(|_| invalid())?;
                if step == 0 {
                    return Err(invalid());
                }
                (range, step)
            }
            None => (item, 1),
        };
        let (from, to) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (
                a.parse().map_err(|_| invalid())?,
                b.parse().map_err(|_| invalid())?,
            )
        } else {
            let a: u32 = range.parse().map_err(|_| invalid())?;
            // `a/n` runs from `a` to the field's end.
            (a, if item.contains('/') { max } else { a })
        };
        if from < min || to > max || from > to {
            return Err(invalid());
        }
        let mut value = from;
        while value <= to {
            bits |= 1 << value;
            let Some(next) = value.checked_add(step) else {
                break;
            };
            value = next;
        }
    }
    Ok((bits, text == "*"))
}

impl Cron {
    pub fn parse(expr: &str) -> Result<Self, ScheduleError> {
        let expr = match expr.trim() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let fields: Vec<&str> = expr.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err(ScheduleError::Invalid(
                "cron is five fields: minute hour day-of-month month day-of-week".into(),
            ));
        };
        let (minutes, _) = field(minute, 0, 59, "minute")?;
        let (hours, _) = field(hour, 0, 23, "hour")?;
        let (days, any_day) = field(day, 1, 31, "day-of-month")?;
        let (months, _) = field(month, 1, 12, "month")?;
        let (mut weekdays, any_weekday) = field(weekday, 0, 7, "day-of-week")?;
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays | 1) & 0x7f;
        }
        Ok(Self {
            minutes,
            hours: hours as u32,
            days: days as u32,
            months: months as u16,
            weekdays: weekdays as u8,
            any_day,
            any_weekday,
        })
    }

    fn day_matches(&self, month: u32, day: u32, weekday: u32) -> bool {
        if self.months & (1 << month) == 0 {
            return false;
        }
        let by_day = self.days & (1 << day) != 0;
        let by_weekday = self.weekdays & (1 << weekday) != 0;
        match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (true, false) => by_weekday,
            (false, true) => by_day,
            (false, false) => by_day || by_weekday,
        }
    }

    /// The first matching minute strictly after local minute `after` (minutes since the epoch).
    fn next_minute(&self, after: i64) -> Option<i64> {
        let start = after + 1;
        let mut day = start.div_euclid(1440);
        let mut from = start.rem_euclid(1440);
        for _ in 0..MAX_SEARCH_DAYS {
            let (_, month, dom) = civil_from_days(day);
            let weekday = (day + 4).rem_euclid(7) as u32;
            if self.day_matches(month, dom, weekday) {
                for hour in (from / 60)..24 {
                    if self.hours & (1 << hour) == 0 {
                        continue;
                    }
                    let first = if hour == from / 60 { from % 60 } else { 0 };
                    for minute in first..60 {
                        if self.minutes & (1 << minute) != 0 {
                            return Some(day * 1440 + hour * 60 + minute);
                        }
                    }
                }
            }
            day += 1;
            from = 0;
        }
        None
    }
}

/// Year, month (1-12) and day (1-31) of a day count since 1970-01-01 (H. Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// A spec's schedule, ready to compute due times.
#[derive(Clone, Copy, Debug)]
enum Timing {
    Every { ms: u64, offset_ms: i64 },
    Cron { cron: Cron, offset_ms: i64 },
}

impl Timing {
    /// The first due time strictly after `t` (ms since the epoch, UTC).
    fn next_after(&self, t: u64) -> Option<u64> {
        let t = i64::try_from(t).ok()?;
        let next = match *self {
            Self::Every { ms, offset_ms } => {
                let ms = i64::try_from(ms).ok()?;
                let local = t.checked_add(offset_ms)?;
                (local.div_euclid(ms) + 1)
                    .checked_mul(ms)?
                    .checked_sub(offset_ms)?
            }
            Self::Cron { cron, offset_ms } => {
                let local_minute = t.checked_add(offset_ms)?.div_euclid(MINUTE_MS);
                cron.next_minute(local_minute)?
                    .checked_mul(MINUTE_MS)?
                    .checked_sub(offset_ms)?
            }
        };
        u64::try_from(next).ok()
    }

    /// The latest due time at or before `now`, given that `first` (≤ `now`) is one.
    fn last_at_or_before(&self, first: u64, now: u64) -> u64 {
        // next_after(t) <= now holds at t = first - 1 and fails at t = now; bisect.
        let (mut low, mut high) = (first.saturating_sub(1), now);
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if self.next_after(mid).is_some_and(|next| next <= now) {
                low = mid;
            } else {
                high = mid;
            }
        }
        self.next_after(low)
            .filter(|due| *due <= now)
            .unwrap_or(first)
    }
}

/// A tick the script has not answered yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct OpenTick {
    tick: u64,
    scheduled_ms: u64,
    delivered_ms: u64,
    /// When it was delivered, on the host's monotonic clock (not kept across restarts).
    #[serde(skip)]
    delivered_mono: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Job {
    spec: JobSpec,
    #[serde(skip)]
    timing: Option<Timing>,
    /// Declared at start (`schedule_declare`); the rest were added at runtime.
    #[serde(default)]
    declared: bool,
    /// The earliest due time not yet handled.
    next_ms: u64,
    /// Due times missed since the last tick, reported with the next one.
    #[serde(default)]
    carried: u64,
    #[serde(default)]
    last_scheduled_ms: Option<u64>,
    #[serde(default)]
    last_run_ms: Option<u64>,
    #[serde(default)]
    last_result: Option<String>,
    #[serde(default)]
    last_duration_ms: Option<u64>,
    #[serde(default)]
    open: Option<OpenTick>,
}

impl Job {
    fn timing(&self) -> Timing {
        self.timing
            .or_else(|| self.spec.timing().ok())
            .unwrap_or(Timing::Every {
                ms: MAX_INTERVAL_MS,
                offset_ms: 0,
            })
    }
}

/// One tick to deliver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tick {
    pub name: String,
    pub tick: u64,
    pub scheduled_ms: u64,
    pub missed: u64,
}

impl Tick {
    /// The `tick` event: `{"event":"tick","name","tick","scheduled_at_ms","missed"}`.
    pub fn event(&self) -> Value {
        crate::protocol::event(
            "tick",
            json!({
                "name": self.name,
                "tick": self.tick.to_string(),
                "scheduled_at_ms": self.scheduled_ms,
                "missed": self.missed,
            }),
        )
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Document {
    jobs: BTreeMap<String, Job>,
}

/// One bot's scheduled jobs.
pub struct Scheduler {
    dir: Option<PathBuf>,
    jobs: BTreeMap<String, Job>,
    next_tick: u64,
    /// The wall clock at the last look: a clock that went back is seen against it.
    last_now: u64,
    dirty: bool,
}

impl Scheduler {
    /// Opens the schedules sealed in `dir`; an unreadable document starts empty, and a tick
    /// that was open when the host stopped is recorded `interrupted`.
    pub fn open(dir: &Path) -> Self {
        let document: Document = hub_store::data_key::read_document(dir, DOCUMENT)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut scheduler = Self::from_jobs(Some(dir.to_path_buf()), document.jobs);
        scheduler.interrupt_all();
        scheduler.dirty = false;
        scheduler
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::from_jobs(None, BTreeMap::new())
    }

    fn from_jobs(dir: Option<PathBuf>, jobs: BTreeMap<String, Job>) -> Self {
        let jobs = jobs
            .into_iter()
            .filter_map(|(name, mut job)| {
                job.timing = Some(job.spec.timing().ok()?);
                (name == job.spec.name && valid_job_name(&name)).then_some((name, job))
            })
            .take(MAX_JOBS)
            .collect();
        Self {
            dir,
            jobs,
            next_tick: 1,
            // The first look recomputes every next run, so one kept from a clock that was
            // ahead never waits for that time to come back.
            last_now: u64::MAX,
            dirty: false,
        }
    }

    /// Makes `name` due at `at` (tests: no waiting for a real minute).
    #[cfg(test)]
    pub fn make_due(&mut self, name: &str, at: u64) {
        if let Some(job) = self.jobs.get_mut(name) {
            job.next_ms = at;
        }
    }

    /// How many jobs were declared at start.
    pub fn declared(&self) -> usize {
        self.jobs.values().filter(|job| job.declared).count()
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Adds or replaces one job. The same spec again keeps its state; a changed one starts its
    /// due times over from `now` (an open tick stays open, so nothing overlaps).
    pub fn set(&mut self, spec: JobSpec, declared: bool, now: u64) -> Result<u64, ScheduleError> {
        if !self.jobs.contains_key(&spec.name) && self.jobs.len() >= MAX_JOBS {
            return Err(ScheduleError::Quota);
        }
        self.put(spec, declared, now)
    }

    fn put(&mut self, spec: JobSpec, declared: bool, now: u64) -> Result<u64, ScheduleError> {
        let timing = spec.timing()?;
        let next = timing
            .next_after(now)
            .ok_or_else(|| ScheduleError::Invalid("this schedule never runs".into()))?;
        self.dirty = true;
        if let Some(job) = self.jobs.get_mut(&spec.name) {
            job.declared = declared;
            if job.spec != spec {
                job.spec = spec;
                job.timing = Some(timing);
                job.next_ms = next;
                job.carried = 0;
            }
            return Ok(job.next_ms);
        }
        self.jobs.insert(
            spec.name.clone(),
            Job {
                spec,
                timing: Some(timing),
                declared,
                next_ms: next,
                carried: 0,
                last_scheduled_ms: None,
                last_run_ms: None,
                last_result: None,
                last_duration_ms: None,
                open: None,
            },
        );
        Ok(next)
    }

    /// Replaces the jobs declared at start with `specs`, all or nothing: declared jobs not
    /// listed are removed, runtime jobs are kept.
    pub fn declare(&mut self, specs: Vec<JobSpec>, now: u64) -> Result<usize, ScheduleError> {
        let mut names = std::collections::BTreeSet::new();
        for spec in &specs {
            if !names.insert(spec.name.as_str()) {
                return Err(ScheduleError::Invalid(format!(
                    "job {} is declared twice",
                    spec.name
                )));
            }
        }
        let kept = self
            .jobs
            .values()
            .filter(|job| !job.declared && !names.contains(job.spec.name.as_str()))
            .count();
        if kept + specs.len() > MAX_JOBS {
            return Err(ScheduleError::Quota);
        }
        self.jobs
            .retain(|name, job| !job.declared || names.contains(name.as_str()));
        let count = specs.len();
        for spec in specs {
            self.put(spec, true, now)?;
        }
        self.dirty = true;
        Ok(count)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let removed = self.jobs.remove(name).is_some();
        self.dirty |= removed;
        removed
    }

    /// Every job with its next due time and last run, for `schedule_list` and `bot crons`.
    pub fn list(&self) -> Value {
        let jobs: Vec<Value> = self
            .jobs
            .values()
            .map(|job| {
                let mut row = json!({
                    "name": job.spec.name,
                    "tz": format_offset(job.spec.offset_minutes),
                    "missed": job.spec.missed.as_str(),
                    "declared": job.declared,
                    "next_ms": job.next_ms,
                    "last_scheduled_ms": job.last_scheduled_ms,
                    "last_run_ms": job.last_run_ms,
                    "last_result": job.last_result,
                    "last_duration_ms": job.last_duration_ms,
                    "running": job.open.is_some(),
                });
                match &job.spec.when {
                    When::Every { text, .. } => row["every"] = json!(text),
                    When::Cron { expr } => row["cron"] = json!(expr),
                }
                row
            })
            .collect();
        json!({"jobs": jobs, "max_jobs": MAX_JOBS})
    }

    /// The script answered `tick` of `name`: the job may run again. A late or unknown answer
    /// changes nothing.
    pub fn ack(&mut self, name: &str, tick: u64, outcome: Result<(), String>, mono: u64) -> bool {
        let Some(job) = self.jobs.get_mut(name) else {
            return false;
        };
        let open = match job.open.take() {
            Some(open) if open.tick == tick => open,
            other => {
                job.open = other;
                return false;
            }
        };
        job.last_duration_ms = Some(mono.saturating_sub(open.delivered_mono));
        job.last_result = Some(match outcome {
            Ok(()) => "ok".to_owned(),
            Err(error) => format!(
                "error: {}",
                error.chars().take(MAX_ERROR_CHARS).collect::<String>()
            ),
        });
        self.dirty = true;
        true
    }

    /// The script stopped or restarted: its open ticks end `interrupted`.
    pub fn interrupt_all(&mut self) {
        for job in self.jobs.values_mut() {
            if job.open.take().is_some() {
                job.last_result = Some("interrupted".into());
                self.dirty = true;
            }
        }
    }

    /// The ticks due at wall time `now` (monotonic `mono`), each job's tick marked open.
    pub fn due(&mut self, now: u64, mono: u64) -> Vec<Tick> {
        let clock_went_back = now.saturating_add(1_000) < self.last_now;
        self.last_now = now;
        let mut ticks = Vec::new();
        for job in self.jobs.values_mut() {
            if let Some(open) = &job.open {
                if mono.saturating_sub(open.delivered_mono) < TICK_TIMEOUT_MS {
                    continue;
                }
                job.open = None;
                job.last_result = Some("timed_out".into());
                self.dirty = true;
            }
            let timing = job.timing();
            if clock_went_back
                && let Some(fresh) = timing.next_after(now)
                && job.next_ms > fresh
            {
                job.next_ms = fresh;
                self.dirty = true;
            }
            if job.next_ms > now {
                continue;
            }
            let Some(tick) = Self::take_due(job, &timing, now) else {
                self.dirty = true;
                continue;
            };
            let tick = Tick {
                name: job.spec.name.clone(),
                tick: self.next_tick,
                ..tick
            };
            self.next_tick += 1;
            job.open = Some(OpenTick {
                tick: tick.tick,
                scheduled_ms: tick.scheduled_ms,
                delivered_ms: now,
                delivered_mono: mono,
            });
            job.last_scheduled_ms = Some(tick.scheduled_ms);
            job.last_run_ms = Some(now);
            self.dirty = true;
            ticks.push(tick);
        }
        ticks
    }

    /// Applies the job's missed-run policy to the due times in `[next_ms, now]`; the tick to
    /// deliver (its `tick` number unset), if any.
    fn take_due(job: &mut Job, timing: &Timing, now: u64) -> Option<Tick> {
        // The newest due time by bisection: a long outage costs a few dozen look-ups, not one
        // per missed run.
        let last = timing.last_at_or_before(job.next_ms, now);
        let mut recent: VecDeque<u64> = VecDeque::new();
        let (count, complete) = match *timing {
            Timing::Every { ms, .. } => {
                // Evenly spaced: counted, and the newest MAX_CATCHUP named, without walking.
                let count = (last - job.next_ms) / ms + 1;
                let kept = count.min(MAX_CATCHUP as u64);
                for index in (0..kept).rev() {
                    recent.push_back(last - index * ms);
                }
                (count, true)
            }
            Timing::Cron { .. } => {
                let mut count = 0_u64;
                let mut complete = true;
                let mut due = Some(job.next_ms);
                while let Some(at) = due.filter(|at| *at <= last) {
                    count += 1;
                    recent.push_back(at);
                    if recent.len() > MAX_CATCHUP {
                        recent.pop_front();
                    }
                    if count >= MAX_COUNTED && at < last {
                        complete = false;
                        break;
                    }
                    due = timing.next_after(at);
                }
                (count, complete)
            }
        };
        let after_last = timing.next_after(last).unwrap_or(u64::MAX);
        // The due times before `last` that its tick stands for (all of them, past the count).
        let before_last = if complete { count - 1 } else { MAX_COUNTED };
        let carried = job.carried;
        let tick = |scheduled_ms, missed: u64| Tick {
            name: String::new(),
            tick: 0,
            scheduled_ms,
            missed: missed.min(MAX_COUNTED),
        };
        match job.spec.missed {
            Missed::Skip => {
                job.next_ms = after_last;
                if now - last <= LATE_MS {
                    job.carried = 0;
                    Some(tick(last, carried.saturating_add(before_last)))
                } else {
                    job.carried = carried.saturating_add(count).min(MAX_COUNTED);
                    None
                }
            }
            Missed::Once => {
                job.next_ms = after_last;
                job.carried = 0;
                Some(tick(last, carried.saturating_add(before_last)))
            }
            Missed::All if !complete => {
                job.next_ms = after_last;
                job.carried = 0;
                Some(tick(last, carried.saturating_add(before_last)))
            }
            Missed::All => {
                let dropped = count - recent.len() as u64;
                let first = recent.pop_front().unwrap_or(last);
                job.next_ms = recent
                    .front()
                    .copied()
                    .or_else(|| timing.next_after(first))
                    .unwrap_or(u64::MAX);
                job.carried = 0;
                Some(tick(first, carried.saturating_add(dropped)))
            }
        }
    }

    /// The document to write when the schedules changed since the last one (a set, a remove, a
    /// delivered or answered tick; never a look that found nothing due), and marks it taken.
    /// The caller writes it outside any lock ([`write_snapshot`]) and calls
    /// [`Self::mark_dirty`] when that failed.
    pub fn snapshot(&mut self) -> Option<Vec<u8>> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        serde_json::to_vec(&Document {
            jobs: self.jobs.clone(),
        })
        .ok()
    }

    /// A taken snapshot was not written: the next one is due again.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Where the schedules are sealed (`None` in memory).
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Seals the schedules now when they changed (a stop; tests).
    pub fn flush(&mut self) -> std::io::Result<()> {
        let Some(bytes) = self.snapshot() else {
            return Ok(());
        };
        let Some(dir) = self.dir.clone() else {
            return Ok(());
        };
        write_snapshot(&dir, &bytes).inspect_err(|_| self.mark_dirty())
    }
}

/// Seals a [`Scheduler::snapshot`] in `dir`.
pub fn write_snapshot(dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    hub_store::data_key::write_document(dir, DOCUMENT, bytes)
}

/// `2026-11-29 09:00`: a time in UTC, to the minute.
pub fn format_utc(ms: u64) -> String {
    let minutes = i64::try_from(ms / 60_000).unwrap_or(i64::MAX);
    let (year, month, day) = civil_from_days(minutes.div_euclid(1440));
    let of_day = minutes.rem_euclid(1440);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        of_day / 60,
        of_day % 60
    )
}

fn format_offset(minutes: i32) -> String {
    if minutes == 0 {
        return "UTC".into();
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60_000;
    const HOUR: u64 = 60 * MIN;
    /// 2026-11-29 00:00:00 UTC, a Sunday.
    const T0: u64 = 1_795_910_400_000;

    fn spec(body: Value) -> JobSpec {
        JobSpec::parse(&body).unwrap()
    }

    fn every(name: &str, every: &str, missed: &str) -> JobSpec {
        spec(json!({"name": name, "every": every, "missed": missed}))
    }

    fn names(ticks: &[Tick]) -> Vec<(String, u64, u64)> {
        ticks
            .iter()
            .map(|t| (t.name.clone(), t.scheduled_ms, t.missed))
            .collect()
    }

    #[test]
    fn the_reference_day_is_a_sunday() {
        let day = (T0 / DAY_MS) as i64;
        assert_eq!(civil_from_days(day), (2026, 11, 29));
        assert_eq!((day + 4).rem_euclid(7), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn intervals_parse_with_a_one_minute_floor() {
        assert_eq!(parse_interval("5m").unwrap(), 5 * MIN);
        assert_eq!(parse_interval("1h30m").unwrap(), 90 * MIN);
        assert_eq!(parse_interval("90s").unwrap(), 90_000);
        assert_eq!(parse_interval("1d").unwrap(), DAY_MS);
        assert!(matches!(
            parse_interval("59s"),
            Err(ScheduleError::Invalid(_))
        ));
        assert!(matches!(
            parse_interval("30s"),
            Err(ScheduleError::Invalid(_))
        ));
        assert!(parse_interval("5").is_err());
        assert!(parse_interval("m").is_err());
        assert!(parse_interval("5x").is_err());
        assert!(parse_interval("367d").is_err());
        assert!(parse_interval("99999999999999999999d").is_err());
    }

    #[test]
    fn offsets_parse_and_named_zones_are_refused() {
        assert_eq!(parse_offset("UTC").unwrap(), 0);
        assert_eq!(parse_offset("+03:00").unwrap(), 180);
        assert_eq!(parse_offset("-0530").unwrap(), -330);
        assert_eq!(parse_offset("+3").unwrap(), 180);
        assert_eq!(parse_offset("UTC+01:30").unwrap(), 90);
        assert!(parse_offset("Europe/Istanbul").is_err());
        assert!(parse_offset("+15:00").is_err());
        assert!(parse_offset("+03:60").is_err());
    }

    #[test]
    fn cron_expressions_find_their_next_minute() {
        let at = |expr: &str, tz: &str, after: u64| {
            spec(json!({"name": "x", "cron": expr, "tz": tz}))
                .timing()
                .unwrap()
                .next_after(after)
                .unwrap()
        };
        assert_eq!(at("0 9 * * *", "UTC", T0), T0 + 9 * HOUR);
        // 09:00 at +03:00 is 06:00 UTC.
        assert_eq!(at("0 9 * * *", "+03:00", T0), T0 + 6 * HOUR);
        assert_eq!(at("*/15 * * * *", "UTC", T0), T0 + 15 * MIN);
        assert_eq!(at("*/15 * * * *", "UTC", T0 + 15 * MIN), T0 + 30 * MIN);
        // Monday 2026-11-30.
        assert_eq!(
            at("30 8 * * 1", "UTC", T0),
            T0 + DAY_MS + 8 * HOUR + 30 * MIN
        );
        assert_eq!(at("0 0 * * 7", "UTC", T0), T0 + 7 * DAY_MS);
        // Both day fields restricted: either matches (the 1st, or a Monday).
        assert_eq!(at("0 0 1 * 1", "UTC", T0), T0 + DAY_MS);
        assert_eq!(at("@monthly", "UTC", T0), T0 + 2 * DAY_MS);
        // Next Feb 29 after 2026: 2028.
        let feb29 = at("0 0 29 2 *", "UTC", T0);
        assert_eq!(civil_from_days((feb29 / DAY_MS) as i64), (2028, 2, 29));
        for bad in [
            "* * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "5-1 * * * *",
            "a * * * *",
        ] {
            assert!(Cron::parse(bad).is_err(), "{bad}");
        }
        let never = JobSpec::parse(&json!({"name": "x", "cron": "0 0 31 2 *"}));
        assert!(matches!(never, Err(ScheduleError::Invalid(_))));
    }

    #[test]
    fn every_is_aligned_to_the_epoch_in_its_zone() {
        let five = every("a", "5m", "skip").timing().unwrap();
        assert_eq!(five.next_after(T0 + 2 * MIN), Some(T0 + 5 * MIN));
        assert_eq!(five.next_after(T0 + 5 * MIN), Some(T0 + 10 * MIN));
        let daily = spec(json!({"name": "d", "every": "1d", "tz": "+03:00"}))
            .timing()
            .unwrap();
        assert_eq!(daily.next_after(T0), Some(T0 + 21 * HOUR));
    }

    #[test]
    fn a_job_ticks_once_per_due_time_and_never_overlaps() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1m", "skip"), false, T0).unwrap();
        assert!(s.due(T0 + 30_000, 0).is_empty());
        let ticks = s.due(T0 + MIN, 1);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + MIN, 0)]);
        // The tick is open: two more due times pass, nothing is delivered.
        assert!(s.due(T0 + 2 * MIN, 2).is_empty());
        assert!(s.due(T0 + 3 * MIN, 3).is_empty());
        assert!(s.ack("a", ticks[0].tick, Ok(()), 3));
        // Skip: the due time at 3m is recent and runs, standing for the one at 2m.
        let next = s.due(T0 + 3 * MIN + 1_000, 4);
        assert_eq!(names(&next), vec![("a".into(), T0 + 3 * MIN, 1)]);
        // A stale answer changes nothing.
        assert!(!s.ack("a", ticks[0].tick, Ok(()), 5));
    }

    #[test]
    fn skip_drops_runs_missed_while_down_and_reports_them_later() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "5m", "skip"), false, T0).unwrap();
        // Down for an hour: twelve due times passed, the last one 2 minutes ago.
        let ticks = s.due(T0 + HOUR + 2 * MIN, 0);
        assert!(ticks.is_empty(), "a late due time is skipped");
        let ticks = s.due(T0 + HOUR + 5 * MIN, 1);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + HOUR + 5 * MIN, 12)]);
    }

    #[test]
    fn once_runs_one_tick_for_every_missed_run() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "5m", "once"), false, T0).unwrap();
        let ticks = s.due(T0 + HOUR + 2 * MIN, 0);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + HOUR, 11)]);
        s.ack("a", ticks[0].tick, Ok(()), 1);
        assert!(s.due(T0 + HOUR + 3 * MIN, 2).is_empty());
        assert_eq!(s.due(T0 + HOUR + 5 * MIN, 3).len(), 1);
    }

    #[test]
    fn all_runs_each_missed_run_in_order_bounded() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1h", "all"), false, T0).unwrap();
        let mut seen = Vec::new();
        let mut mono = 0;
        let now = T0 + 3 * HOUR + MIN;
        loop {
            let ticks = s.due(now, mono);
            mono += 1;
            let Some(tick) = ticks.first() else { break };
            seen.push((tick.scheduled_ms, tick.missed));
            s.ack("a", tick.tick, Ok(()), mono);
        }
        assert_eq!(
            seen,
            vec![(T0 + HOUR, 0), (T0 + 2 * HOUR, 0), (T0 + 3 * HOUR, 0)]
        );
        // Down for a long time: only the newest MAX_CATCHUP run, the rest are counted.
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1m", "all"), false, T0).unwrap();
        let now = T0 + 1_000 * MIN;
        let first = s.due(now, 0);
        assert_eq!(first[0].missed, 1_000 - MAX_CATCHUP as u64);
        assert_eq!(
            first[0].scheduled_ms,
            T0 + (1_001 - MAX_CATCHUP as u64) * MIN
        );
        let mut delivered = 1;
        let mut mono = 1;
        s.ack("a", first[0].tick, Ok(()), mono);
        while let Some(tick) = s.due(now, mono).first().cloned() {
            assert_eq!(tick.missed, 0);
            delivered += 1;
            mono += 1;
            s.ack("a", tick.tick, Ok(()), mono);
        }
        assert_eq!(delivered, MAX_CATCHUP);
    }

    #[test]
    fn a_huge_gap_is_counted_without_walking_it_all() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1m", "once"), false, T0).unwrap();
        // Two years of minutes: counted up to the cap, the newest due time runs.
        let now = T0 + 2 * 366 * DAY_MS + 30_000;
        let ticks = s.due(now, 0);
        assert_eq!(ticks[0].missed, MAX_COUNTED);
        assert_eq!(ticks[0].scheduled_ms, now - 30_000);
        s.ack("a", ticks[0].tick, Ok(()), 1);
        assert!(s.due(now + 1_000, 2).is_empty());
    }

    #[test]
    fn an_unanswered_tick_times_out_on_the_monotonic_clock() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1m", "skip"), false, T0).unwrap();
        let ticks = s.due(T0 + MIN, 0);
        assert_eq!(ticks.len(), 1);
        assert!(s.due(T0 + 5 * MIN, TICK_TIMEOUT_MS - 1).is_empty());
        let again = s.due(T0 + 11 * MIN, TICK_TIMEOUT_MS);
        assert_eq!(names(&again), vec![("a".into(), T0 + 11 * MIN, 9)]);
        let list = s.list();
        assert_eq!(list["jobs"][0]["last_result"], "timed_out");
    }

    #[test]
    fn a_failing_job_records_its_error_and_runs_again() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1m", "skip"), false, T0).unwrap();
        let tick = s.due(T0 + MIN, 0).remove(0);
        assert!(s.ack("a", tick.tick, Err("boom".repeat(100)), 7));
        let row = &s.list()["jobs"][0];
        assert!(
            row["last_result"]
                .as_str()
                .unwrap()
                .starts_with("error: boomboom")
        );
        assert!(row["last_result"].as_str().unwrap().len() <= 7 + MAX_ERROR_CHARS);
        assert_eq!(row["last_duration_ms"], 7);
        assert_eq!(s.due(T0 + 2 * MIN, 8).len(), 1);
    }

    #[test]
    fn a_clock_moved_back_moves_the_next_run_back() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1h", "skip"), false, T0 + 10 * HOUR)
            .unwrap();
        assert!(s.due(T0 + 10 * HOUR + MIN, 0).is_empty());
        // The clock goes back ten hours: the job runs in an hour, not in ten.
        assert!(s.due(T0 + 30 * MIN, 1).is_empty());
        let ticks = s.due(T0 + HOUR, 2);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + HOUR, 0)]);
    }

    #[test]
    fn a_next_run_kept_from_a_clock_that_was_ahead_is_pulled_back_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Scheduler::open(dir.path());
        // Scheduled while the clock said ten years from now.
        s.set(every("a", "1h", "skip"), false, T0 + 3_650 * DAY_MS)
            .unwrap();
        s.flush().unwrap();
        let mut reopened = Scheduler::open(dir.path());
        assert!(reopened.due(T0 + 30 * MIN, 0).is_empty());
        let ticks = reopened.due(T0 + HOUR, 1);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + HOUR, 0)]);
    }

    #[test]
    fn a_clock_moved_forward_makes_missed_runs() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1h", "once"), false, T0).unwrap();
        let ticks = s.due(T0 + 5 * DAY_MS + 30 * MIN, 0);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + 5 * DAY_MS, 119)]);
    }

    #[test]
    fn jobs_are_bounded_and_a_removed_one_frees_its_slot() {
        let mut s = Scheduler::in_memory();
        for i in 0..MAX_JOBS {
            s.set(every(&format!("j{i}"), "5m", "skip"), false, T0)
                .unwrap();
        }
        assert_eq!(
            s.set(every("one-more", "5m", "skip"), false, T0),
            Err(ScheduleError::Quota)
        );
        // Changing an existing job is never refused.
        s.set(every("j0", "10m", "skip"), false, T0).unwrap();
        assert!(s.remove("j1"));
        s.set(every("one-more", "5m", "skip"), false, T0).unwrap();
        assert_eq!(s.len(), MAX_JOBS);
    }

    #[test]
    fn declare_replaces_the_declared_jobs_and_keeps_runtime_ones() {
        let mut s = Scheduler::in_memory();
        s.set(every("reminder:1", "1d", "skip"), false, T0).unwrap();
        s.declare(vec![every("a", "5m", "skip"), every("b", "5m", "skip")], T0)
            .unwrap();
        let next_a = s.list()["jobs"][0]["next_ms"].clone();
        s.declare(vec![every("a", "5m", "skip")], T0 + MIN).unwrap();
        let list = s.list();
        let jobs: Vec<&str> = list["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["name"].as_str().unwrap())
            .collect();
        assert_eq!(jobs, vec!["a", "reminder:1"]);
        assert_eq!(
            list["jobs"][0]["next_ms"], next_a,
            "the same spec keeps its state"
        );
        assert!(matches!(
            s.declare(vec![every("a", "5m", "skip"), every("a", "1m", "skip")], T0),
            Err(ScheduleError::Invalid(_))
        ));
        let too_many = (0..MAX_JOBS)
            .map(|i| every(&format!("d{i}"), "5m", "skip"))
            .collect();
        assert_eq!(s.declare(too_many, T0), Err(ScheduleError::Quota));
        assert_eq!(s.len(), 2, "a refused declare changes nothing");
    }

    #[test]
    fn schedules_survive_a_restart_and_an_open_tick_is_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Scheduler::open(dir.path());
        s.set(every("a", "1m", "once"), false, T0).unwrap();
        s.set(
            spec(json!({"name": "digest", "cron": "0 9 * * *", "tz": "+03:00"})),
            true,
            T0,
        )
        .unwrap();
        let tick = s.due(T0 + MIN, 0).remove(0);
        assert_eq!(tick.name, "a");
        s.flush().unwrap();
        let file = std::fs::read(dir.path().join(DOCUMENT)).unwrap();
        assert!(
            !file.windows(6).any(|w| w == b"digest"),
            "the file is sealed"
        );

        let mut reopened = Scheduler::open(dir.path());
        let list = reopened.list();
        assert_eq!(list["jobs"].as_array().unwrap().len(), 2);
        assert_eq!(list["jobs"][0]["last_result"], "interrupted");
        assert_eq!(list["jobs"][0]["running"], false);
        assert_eq!(list["jobs"][1]["cron"], "0 9 * * *");
        assert_eq!(list["jobs"][1]["tz"], "+03:00");
        assert_eq!(list["jobs"][1]["declared"], true);
        assert_eq!(list["jobs"][1]["next_ms"], T0 + 6 * HOUR);
        // Down for ten minutes: `once` runs one tick for the nine missed.
        let ticks = reopened.due(T0 + 11 * MIN, 0);
        assert_eq!(names(&ticks), vec![("a".into(), T0 + 11 * MIN, 9)]);
    }

    #[test]
    fn a_corrupt_document_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        hub_store::data_key::write_document(dir.path(), DOCUMENT, b"{not json").unwrap();
        assert!(Scheduler::open(dir.path()).is_empty());
        hub_store::data_key::write_document(
            dir.path(),
            DOCUMENT,
            br#"{"jobs":{"x":{"spec":{"name":"x","when":{"cron":{"expr":"nope"}}},"next_ms":0}}}"#,
        )
        .unwrap();
        assert!(
            Scheduler::open(dir.path()).is_empty(),
            "an unreadable job is dropped"
        );
    }

    #[test]
    fn specs_refuse_bad_names_and_ambiguous_timing() {
        for body in [
            json!({"every": "5m"}),
            json!({"name": "", "every": "5m"}),
            json!({"name": "a b", "every": "5m"}),
            json!({"name": "x".repeat(65), "every": "5m"}),
            json!({"name": "a"}),
            json!({"name": "a", "every": "5m", "cron": "* * * * *"}),
            json!({"name": "a", "every": "5m", "missed": "sometimes"}),
            json!({"name": "a", "every": "5m", "tz": 3}),
        ] {
            assert!(JobSpec::parse(&body).is_err(), "{body}");
        }
    }

    #[test]
    fn long_texts_are_refused() {
        let long_cron = format!("0 {} * * *", "0,".repeat(70) + "0");
        assert!(long_cron.len() > 128);
        for body in [
            json!({"name": "a", "cron": long_cron}),
            json!({"name": "a", "every": "1m".repeat(40)}),
            json!({"name": "a", "every": "5m", "tz": format!("+03:00{}", " ".repeat(40))}),
        ] {
            assert!(
                matches!(JobSpec::parse(&body), Err(ScheduleError::Invalid(_))),
                "{body}"
            );
        }
    }

    #[test]
    fn a_huge_cron_step_does_not_overflow() {
        let cron = Cron::parse("59/4294967295 * * * *").unwrap();
        assert_eq!(cron.minutes, 1 << 59);
        let cron = Cron::parse("*/4294967295 0 * * *").unwrap();
        assert_eq!(cron.minutes, 1);
    }

    #[test]
    fn a_look_with_nothing_due_leaves_nothing_to_write() {
        let mut s = Scheduler::in_memory();
        s.set(every("a", "1h", "skip"), false, T0).unwrap();
        assert!(s.snapshot().is_some(), "a new job is written");
        assert!(s.snapshot().is_none());
        for second in 1..100 {
            assert!(s.due(T0 + second * 1_000, second).is_empty());
        }
        assert!(s.snapshot().is_none(), "looking changes nothing on disk");
        assert_eq!(s.due(T0 + HOUR, 200).len(), 1);
        assert!(s.snapshot().is_some(), "a delivered tick is written");
    }

    #[test]
    fn a_cron_job_down_for_years_counts_without_walking_every_minute() {
        let mut s = Scheduler::in_memory();
        s.set(
            spec(json!({"name": "c", "cron": "* * * * *", "missed": "all"})),
            false,
            T0,
        )
        .unwrap();
        let now = T0 + 2 * 366 * DAY_MS + 30_000;
        let ticks = s.due(now, 0);
        assert_eq!(ticks.len(), 1);
        assert_eq!(ticks[0].scheduled_ms, now - 30_000);
        assert_eq!(ticks[0].missed, MAX_COUNTED);
    }

    #[test]
    fn tick_events_take_the_protocol_shape() {
        let tick = Tick {
            name: "digest".into(),
            tick: 7,
            scheduled_ms: T0,
            missed: 2,
        };
        assert_eq!(
            tick.event(),
            json!({"v": 1, "type": "event", "event": "tick", "name": "digest", "tick": "7",
                "scheduled_at_ms": T0, "missed": 2})
        );
    }
}
