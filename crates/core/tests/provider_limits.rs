//! Ported from the donor's `tests/provider-limits.test.ts` (5 tests). The donor's messages came from its two
//! dropped CLI providers; their product names are replaced with neutral ones (the shapes are kept), and the
//! provider is always pi. The timeout table is keyed by pi's thinking levels instead of the donor's efforts.

use anvil_core::ai::provider_limits::{
    PROVIDER_PAUSE_BACKOFF_MS, PauseKind, THINKING_LEVELS, briefing_model_timeout_ms,
    expired_provider_failure, parse_reset_time, provider_pause, provider_pause_notice,
};
use chrono::{Local, TimeZone};

fn at(month: u32, day: u32, hours: u32, minutes: u32, year: i32) -> i64 {
    Local
        .with_ymd_and_hms(year, month + 1, day, hours, minutes, 0)
        .single()
        .unwrap()
        .timestamp_millis()
}
// Saturday 15 November 2026, 10:00 local time.
fn now() -> i64 {
    at(10, 15, 10, 0, 2026)
}

const DATED: &str = "You’ve hit your usage limit. Visit https://example.com/settings/usage to purchase more credits or try again at Nov 13th, 2026 1:25 PM.";
const TODAY: &str = "You’ve hit your usage limit. Visit https://example.com/settings/usage to purchase more credits or try again at 1:25 PM.";
const RATE: &str = "API Error: Request rejected (429) · This request would exceed your account's rate limit. Please try again later.";
const GATEWAY: &str = "API Error: 503 auth_unavailable: no auth available (providers=local, model=qwen3.8-flash; last upstream error: rate_limit_error: This request would exceed your account's rate limit. Please try again later.)";
const AUTH: &str = "Failed to authenticate: OAuth session expired and could not be refreshed";

#[test]
fn reset_times_parse_from_the_forms_providers_print() {
    let now = now();
    assert_eq!(parse_reset_time(DATED, now), Some(at(10, 13, 13, 25, 2026)));
    assert_eq!(parse_reset_time(TODAY, now), Some(at(10, 15, 13, 25, 2026)));
    // A bare time already past today is tomorrow.
    assert_eq!(
        parse_reset_time("try again at 9:05 AM", now),
        Some(at(10, 16, 9, 5, 2026))
    );
    assert_eq!(
        parse_reset_time("You've hit your limit · resets 3pm (Europe/Berlin)", now),
        Some(at(10, 15, 15, 0, 2026))
    );
    assert_eq!(
        parse_reset_time("Weekly limit reached · resets Nov 17, 9am", now),
        Some(at(10, 17, 9, 0, 2026))
    );
    assert_eq!(
        parse_reset_time("spend limit reached · resets Jan 2", now),
        Some(at(0, 2, 0, 0, 2027))
    );
    assert_eq!(
        parse_reset_time("Rate limited. Try again in 20 minutes.", now),
        Some(now + 20 * 60_000)
    );
    assert_eq!(
        parse_reset_time("usage limit reached|1763215200", now),
        Some(1_763_215_200_000)
    );
    assert_eq!(parse_reset_time(RATE, now), None);
}

#[test]
fn limits_rate_limits_and_expired_sign_ins_pause_a_provider_other_failures_do_not() {
    let now = now();
    let usage = provider_pause(TODAY, now).unwrap();
    assert_eq!(
        (usage.kind, usage.until, usage.reset_known),
        (PauseKind::Usage, at(10, 15, 13, 25, 2026), true)
    );
    let rate = provider_pause(RATE, now).unwrap();
    assert_eq!(
        (rate.kind, rate.until, rate.reset_known),
        (PauseKind::Rate, now + PROVIDER_PAUSE_BACKOFF_MS.rate, false)
    );
    assert_eq!(provider_pause(GATEWAY, now).unwrap().kind, PauseKind::Rate);
    let auth = provider_pause(AUTH, now).unwrap();
    assert_eq!(
        (auth.kind, auth.until),
        (PauseKind::Auth, now + PROVIDER_PAUSE_BACKOFF_MS.auth)
    );
    // A reset already past, such as an old message read again, falls back to the backoff.
    assert_eq!(
        provider_pause(DATED, now).unwrap().until,
        now + PROVIDER_PAUSE_BACKOFF_MS.usage
    );
    for message in [
        "Briefing exceeded 90 seconds.",
        "The model returned an invalid briefing.",
        "ANVIL_CANCELLED",
        "This change updated during briefing.",
    ] {
        assert!(provider_pause(message, now).is_none(), "{message}");
    }
}

#[test]
fn the_notice_names_the_provider_and_when_automatic_briefings_resume() {
    let now = now();
    let pause = provider_pause(TODAY, now).unwrap();
    let time = Local
        .timestamp_millis_opt(at(10, 15, 13, 25, 2026))
        .unwrap()
        .format("%-I:%M %p")
        .to_string();
    assert_eq!(
        provider_pause_notice(&pause, now),
        format!(
            "pi usage limit reached. Automatic briefings resume at {time}. You can still generate one manually."
        )
    );
    let mut tomorrow = pause.clone();
    tomorrow.until = at(10, 16, 9, 0, 2026);
    assert!(provider_pause_notice(&tomorrow, now).contains(" tomorrow."));
    let auth = provider_pause(AUTH, now).unwrap();
    assert!(provider_pause_notice(&auth, now).starts_with("pi needs you to sign in again."));
}

#[test]
fn saved_limit_failures_expire_after_their_reset() {
    let now = now();
    let failed_at = at(10, 12, 23, 5, 2026);
    assert!(expired_provider_failure(Some(DATED), failed_at, now));
    assert!(!expired_provider_failure(
        Some(TODAY),
        at(10, 15, 9, 0, 2026),
        now
    ));
    assert!(!expired_provider_failure(
        Some("Briefing exceeded 90 seconds."),
        failed_at,
        now
    ));
    assert!(!expired_provider_failure(None, failed_at, now));
}

#[test]
fn model_timeouts_grow_with_thinking_and_keep_a_ceiling() {
    let values: Vec<i64> = THINKING_LEVELS
        .iter()
        .map(|l| briefing_model_timeout_ms(l))
        .collect();
    assert_eq!(values[0], 90_000);
    let mut sorted = values.clone();
    sorted.sort();
    assert_eq!(sorted, values);
    assert!(values.iter().all(|&v| v <= 300_000));
}
