//! Provider failures that will repeat until something outside Anvil changes: a usage limit, a rate limit, or an
//! expired sign-in. Ported from the donor's `lib/provider-limits.ts`; the provider is always pi, and the timeout
//! table is keyed by pi's thinking levels.

use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseKind {
    Usage,
    Rate,
    Auth,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderPause {
    pub kind: PauseKind,
    /// Epoch ms when automatic work may start again.
    pub until: i64,
    /// Whether `until` came from the provider's message, rather than a backoff.
    pub reset_known: bool,
    /// The provider's own message, for details.
    pub message: String,
    /// Epoch ms when the pause was recorded.
    pub at: i64,
}

pub struct Backoff {
    pub usage: i64,
    pub rate: i64,
    pub auth: i64,
}
/// Backoffs when the provider gives no reset time.
pub const PROVIDER_PAUSE_BACKOFF_MS: Backoff = Backoff {
    usage: 60 * 60_000,
    rate: 15 * 60_000,
    auth: 30 * 60_000,
};
/// A parsed reset beyond this is treated as a misread, and the backoff is used instead. Weekly limits fit.
const MAX_RESET_MS: i64 = 8 * 24 * 60 * 60_000;
const DAY_MS: i64 = 86_400_000;

static USAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)usage limit|hit your (?:usage )?limit|limit reached|out of credits|quota exceeded|insufficient_quota|credit balance (?:is )?too low|spend limit|usage not included|reached your (?:weekly |daily |monthly )?(?:usage )?limit").unwrap()
});
static RATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)rate[ _-]?limit|too many requests|\b429\b|overloaded|\b529\b").unwrap()
});
// The donor's CLI-specific "log in" hint is dropped; the rest is generic.
static AUTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)failed to authenticate|oauth session expired|please run /login|not logged in|invalid api key|authentication_error|auth_unavailable|sign in again|\b401\b|unauthori[sz]ed").unwrap()
});
static EPOCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\|(\d{10})(?:\D|$)").unwrap());
static RELATIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bin\s+(?:about\s+)?(\d+(?:\.\d+)?)\s*(seconds?|secs?|minutes?|mins?|hours?|hrs?|days?)\b").unwrap()
});
static ANCHOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:try again|resets?|reset|available again|resume)\s+(?:at|on|after)?\s*([^.;()\n]+)").unwrap()
});
static DATED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^([A-Za-z]{3})[a-z]*\.?\s+(\d{1,2})(?:st|nd|rd|th)?,?(?:\s+(\d{4}))?,?\s*(?:at\s+)?(.*)$",
    )
    .unwrap()
});
static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(\d{1,2})(?::(\d{2}))?\s*([ap]\.?m\.?)?").unwrap());
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// "1:25 PM", "3pm", "13:05" → (hours, minutes).
fn clock(text: &str) -> Option<(u32, u32)> {
    let m = CLOCK.captures(text.trim())?;
    if m.get(2).is_none() && m.get(3).is_none() {
        return None;
    }
    let mut hours: u32 = m[1].parse().ok()?;
    let minutes: u32 = m.get(2).map_or(Some(0), |v| v.as_str().parse().ok())?;
    let meridiem = m
        .get(3)
        .map(|v| v.as_str().to_ascii_lowercase().as_bytes()[0]);
    if minutes > 59 || hours > 23 || (meridiem.is_some() && !(1..=12).contains(&hours)) {
        return None;
    }
    if meridiem == Some(b'p') && hours < 12 {
        hours += 12;
    }
    if meridiem == Some(b'a') && hours == 12 {
        hours = 0;
    }
    Some((hours, minutes))
}

fn local_ms(year: i32, month0: u32, day: u32, hours: u32, minutes: u32) -> Option<i64> {
    let date = NaiveDate::from_ymd_opt(year, month0 + 1, day)?.and_hms_opt(hours, minutes, 0)?;
    Local
        .from_local_datetime(&date)
        .earliest()
        .map(|d| d.timestamp_millis())
}

/// The reset time in a provider message, in local time: "try again at 1:25 PM", "try again at Nov 13th, 2026
/// 1:25 PM", "resets 3pm (Europe/Berlin)", "resets Nov 16, 9am", "try again in 2 hours", "limit reached|1763212345".
pub fn parse_reset_time(message: &str, now: i64) -> Option<i64> {
    if let Some(m) = EPOCH.captures(message) {
        return Some(m[1].parse::<i64>().ok()? * 1000);
    }
    if let Some(m) = RELATIVE.captures(message) {
        let unit = m[2].to_ascii_lowercase();
        let scale = match unit.as_bytes()[0] {
            b's' => 1000.0,
            b'm' => 60_000.0,
            b'h' => 3_600_000.0,
            _ => 86_400_000.0,
        };
        return Some(now + (m[1].parse::<f64>().ok()? * scale) as i64);
    }
    let anchor = ANCHOR.captures(message)?;
    let text = anchor[1].trim();
    let base = Local.timestamp_millis_opt(now).single()?;
    if let Some(d) = DATED.captures(text) {
        let month = MONTHS
            .iter()
            .position(|m| *m == d[1].to_ascii_lowercase())? as u32;
        let (hours, minutes) = clock(d.get(4).map_or("", |v| v.as_str())).unwrap_or((0, 0));
        let day: u32 = d[2].parse().ok()?;
        let year = d
            .get(3)
            .map_or(base.year(), |y| y.as_str().parse().unwrap_or(base.year()));
        let mut value = local_ms(year, month, day, hours, minutes)?;
        // "Jan 2" read in late December is next year.
        if d.get(3).is_none() && value < now - 180 * DAY_MS {
            value = local_ms(year + 1, month, day, hours, minutes)?;
        }
        return Some(value);
    }
    let (hours, minutes) = clock(text)?;
    let value = local_ms(base.year(), base.month0(), base.day(), hours, minutes)?;
    // A bare time already past today means the same time tomorrow.
    Some(if value <= now { value + DAY_MS } else { value })
}

/// Classify a provider failure that will repeat until a reset or a new sign-in.
pub fn provider_pause(error: &str, now: i64) -> Option<ProviderPause> {
    let message = error.trim();
    let kind = if USAGE.is_match(message) {
        PauseKind::Usage
    } else if RATE.is_match(message) {
        PauseKind::Rate
    } else if AUTH.is_match(message) {
        PauseKind::Auth
    } else {
        return None;
    };
    let reset = if kind == PauseKind::Auth {
        None
    } else {
        parse_reset_time(message, now)
    };
    let reset_known = reset.is_some_and(|r| r > now && r - now <= MAX_RESET_MS);
    let backoff = match kind {
        PauseKind::Usage => PROVIDER_PAUSE_BACKOFF_MS.usage,
        PauseKind::Rate => PROVIDER_PAUSE_BACKOFF_MS.rate,
        PauseKind::Auth => PROVIDER_PAUSE_BACKOFF_MS.auth,
    };
    Some(ProviderPause {
        kind,
        until: if reset_known {
            reset.unwrap()
        } else {
            now + backoff
        },
        reset_known,
        message: message.chars().take(600).collect(),
        at: now,
    })
}

/// Whether a stored failure message is a provider pause whose reset has already passed.
pub fn expired_provider_failure(message: Option<&str>, failed_at: i64, now: i64) -> bool {
    message
        .and_then(|m| provider_pause(m, failed_at))
        .is_some_and(|p| p.until <= now)
}

fn when(until: i64, now: i64) -> String {
    let (Some(date), Some(today)) = (
        Local.timestamp_millis_opt(until).single(),
        Local.timestamp_millis_opt(now).single(),
    ) else {
        return String::new();
    };
    let time = date.format("%-I:%M %p").to_string();
    if date.date_naive() == today.date_naive() {
        time
    } else if date.date_naive() == today.date_naive() + Duration::days(1) {
        format!("{time} tomorrow")
    } else {
        format!("{}, {time}", date.format("%a, %b %-d"))
    }
}

/// One line for the activity panel and the queue: what happened, and when automatic briefings resume.
pub fn provider_pause_notice(pause: &ProviderPause, now: i64) -> String {
    let reason = match pause.kind {
        PauseKind::Usage => "pi usage limit reached.",
        PauseKind::Rate => "pi is rate limiting requests.",
        PauseKind::Auth => "pi needs you to sign in again.",
    };
    format!(
        "{reason} Automatic briefings resume at {}. You can still generate one manually.",
        when(pause.until, now)
    )
}

/// pi's thinking levels, lowest first (`set_thinking_level`).
pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// How long a briefing's model call may run. 90 seconds stays the floor; higher thinking reasons longer. The
/// ceiling keeps a hung pi from holding the queue. An unknown level gets the ceiling.
pub fn briefing_model_timeout_ms(level: &str) -> i64 {
    match level {
        "off" | "minimal" | "low" => 90_000,
        "medium" => 120_000,
        "high" => 180_000,
        "xhigh" => 240_000,
        _ => 300_000,
    }
}
