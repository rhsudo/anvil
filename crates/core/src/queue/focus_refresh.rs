//! Ported from the donor's `lib/focus-refresh.ts` (`freshnessLabel`; the throttle is a renderer concern).

/// "Checked just now", "Checked 2m ago": when Anvil last read this from Forgejo.
pub fn freshness_label(checked_at: i64, now: i64) -> String {
    let minutes = (now - checked_at).max(0) / 60_000;
    if minutes < 1 {
        return "Checked just now".into();
    }
    if minutes < 60 {
        return format!("Checked {minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("Checked {hours}h ago");
    }
    format!("Checked {}d ago", hours / 24)
}
