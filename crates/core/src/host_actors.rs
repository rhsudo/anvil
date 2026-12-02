//! Ported from the donor's actor helpers (`lib/<host>-actors.ts`).

/// Same account, compared case-insensitively. Empty or missing logins never match.
pub fn same_login(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// Bot accounts: a `[bot]` suffix, or the account Forgejo Actions reports as the actor of workflow runs.
// shortcut: the Actions login is assumed to be `forgejo-actions`; not seen in the G5a capture (a single-user repo with no bot); verify when a
// timeline with an Actions comment is captured.
pub fn is_automation(login: Option<&str>) -> bool {
    let Some(login) = login else { return false };
    let lower = login.to_ascii_lowercase();
    lower.ends_with("[bot]") || lower == "forgejo-actions" || lower == "gitea-actions"
}
