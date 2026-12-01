//! Ported from the donor's actor helpers (`lib/<host>-actors.ts`).

/// Same account, compared case-insensitively. Empty or missing logins never match.
pub fn same_login(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// Bot accounts: a `[bot]` suffix, or the account Forgejo Actions reports as the actor of workflow runs.
// shortcut: the Actions login is assumed to be `forgejo-actions`; verify against a live instance in G5.
pub fn is_automation(login: Option<&str>) -> bool {
    let Some(login) = login else { return false };
    let lower = login.to_ascii_lowercase();
    lower.ends_with("[bot]") || lower == "forgejo-actions" || lower == "gitea-actions"
}
