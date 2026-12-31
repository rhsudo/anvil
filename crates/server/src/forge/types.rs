//! What crosses the `Forge` trait: Anvil's own types and enums, never a forge client's.

use std::collections::HashSet;

use anvil_core::host_access::{HostFailure, access_message};
use anvil_core::queue::signals::{Checks, ChecksState, QueueSignals};
use anvil_core::workbench::{PrState, ReviewMember, Role};
use url::Url;

/// An access token. `Debug` is redacted and there is no `Display`, so it cannot reach a log by formatting.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Parses a base URL as typed in settings: http(s) only, stored without a trailing slash.
pub fn base_url(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw.trim()).map_err(|e| format!("Not a URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(
            "The Forgejo base URL must start with http:// or https:// and name a host.".into(),
        );
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// Why a forge call failed: the host's failure, or the forge's refusal of a write in its own words.
#[derive(Clone, PartialEq, Eq)]
pub enum ForgeError {
    Host(HostFailure),
    /// The words for the user, as the forge gave them (or the access message when it gave none).
    Refused(String),
}

/// The inner value's `Debug`, so `{e:?}` in a message reads as it did when callers held a `HostFailure` or a `String`.
impl std::fmt::Debug for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(h) => h.fmt(f),
            Self::Refused(s) => s.fmt(f),
        }
    }
}

impl std::fmt::Display for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(h) => f.write_str(&access_message(h, None)),
            Self::Refused(s) => f.write_str(s),
        }
    }
}

/// How a PR merges: the methods Anvil offers (`anvil_core::pr::actions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Rebase,
    RebaseMerge,
    Squash,
    FastForwardOnly,
}

impl MergeMethod {
    pub const ALL: [Self; 5] = [
        Self::Merge,
        Self::Rebase,
        Self::RebaseMerge,
        Self::Squash,
        Self::FastForwardOnly,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::RebaseMerge => "rebase-merge",
            Self::Squash => "squash",
            Self::FastForwardOnly => "fast-forward-only",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == s)
    }
}

/// How a PR is brought up to date with its base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStyle {
    Merge,
    Rebase,
}

/// A PR edit: only the fields that are set change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrEdit {
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<PrState>,
    pub assignees: Option<Vec<String>>,
    pub milestone: Option<i64>,
    /// The branch it goes into. A forge refuses it on a closed or merged PR.
    pub base: Option<String>,
}

/// One PR write (G11). Each is sent once; a failure is the forge's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrWrite {
    Merge {
        method: MergeMethod,
        title: String,
        message: String,
        head_sha: String,
        delete_branch: bool,
        when_checks_succeed: bool,
        /// Merge past checks that haven't passed: the reader's reason, empty on a forge that keeps none.
        skip_checks: Option<String>,
    },
    CancelAutoMerge,
    Update(UpdateStyle),
    Edit(PrEdit),
    /// The edit that takes the PR out of `WIP:`, then its CI: once per head, and none for a head that passed. An edit
    /// alone starts none. Safe to send again after a failure.
    Ready(PrEdit),
    Comment(String),
    RequestReviewers(Vec<String>),
    RemoveReviewers(Vec<String>),
    AddLabels(Vec<i64>),
    RemoveLabel(i64),
    DeleteBranch {
        repo: String,
        branch: String,
    },
}

/// A PR found by a search: enough to read it in full.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub repo: String,
    pub number: u64,
    pub role: Role,
    pub updated_at: String,
}

/// What discovery found: search hits, watched repositories' open PRs, and warnings about repositories it could not
/// read.
pub type Discovered = (Vec<Found>, Vec<ReviewMember>, Vec<String>);

/// What the base branch's protection asks of a merge, as any reader of the repository sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaseRules {
    pub required_approvals: u32,
    /// Whether the signed-in user may merge into the branch (Forgejo's merge allowlist).
    pub can_merge: bool,
    /// Whether a PR must be up to date with the branch to merge (`block_on_outdated_branch`).
    pub must_be_current: bool,
    /// Whether the rule asks for passing checks to merge (`enable_status_check`).
    // shortcut: any check counts as required; match `status_check_contexts` by name if a rule that names a few reads
    // as stricter than the forge is.
    pub requires_checks: bool,
    /// Whether a repository administrator may merge past the rule, and Anvil can judge everything else it asks: the
    /// forge's override skips the whole rule, not only its checks.
    pub admin_may_skip: bool,
}

impl Default for BaseRules {
    fn default() -> Self {
        Self {
            required_approvals: 0,
            can_merge: true,
            must_be_current: false,
            requires_checks: false,
            admin_may_skip: false,
        }
    }
}

impl BaseRules {
    /// The head's checks as the rule counts them: one that asks for checks waits for them, so a head with none yet is
    /// pending, as Forgejo has it.
    pub fn required(&self, checks: Checks) -> Checks {
        match checks.state {
            ChecksState::Neutral if self.requires_checks => Checks {
                state: ChecksState::Pending,
                ..checks
            },
            _ => checks,
        }
    }
}

/// What the Summary tab reads, as the forge's JSON: the PR's timeline, its reviews and its commits.
pub struct SummarySources {
    pub timeline: Vec<serde_json::Value>,
    pub reviews: Vec<serde_json::Value>,
    pub commits: Vec<serde_json::Value>,
}

/// What the PR actions read (G11), as the forge's JSON: the PR, its repository (merge styles, permissions), its
/// reviews and its timeline (auto-merge events).
pub struct ActionSources {
    pub pull: serde_json::Value,
    pub repo: serde_json::Value,
    pub reviews: Vec<serde_json::Value>,
    pub timeline: Vec<serde_json::Value>,
    /// Why the forge's own gates hold a merge now, in its words (Local's); `None` for a forge that judges a merge
    /// only when it is sent.
    pub held: Option<String>,
    /// Its checks, in words, when they alone hold the merge and the reader may merge past them (Local's).
    pub skips: Option<String>,
    /// The remotes a merged PR's base didn't reach (Local's).
    pub failed_pushes: Vec<crate::local::prs::FailedPush>,
}

/// What the pickers offer: people who can review, people who can be assigned, labels and open milestones.
pub struct Candidates {
    pub reviewers: Vec<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<serde_json::Value>,
    pub milestones: Vec<serde_json::Value>,
}

/// What the queue's sync reads.
#[derive(Clone, Debug, Default)]
pub struct Prefs {
    pub watched: Vec<String>,
    pub inactivity_days: u32,
    /// Watched repositories are read only when the queue shows all PRs, as in the donor.
    pub include_watched: bool,
    /// Starred PRs stay whatever their age.
    pub starred: HashSet<String>,
}

/// A queue member as last read, and its signals.
#[derive(Clone, Debug, PartialEq)]
pub struct Cached {
    pub member: ReviewMember,
    pub signals: Option<QueueSignals>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forge_error_debug_is_the_inner_value() {
        assert_eq!(
            format!("{:?}", ForgeError::Host(HostFailure::NotFound)),
            format!("{:?}", HostFailure::NotFound)
        );
        assert_eq!(format!("{:?}", ForgeError::Refused("no".into())), "\"no\"");
    }

    #[test]
    fn merge_method_round_trips() {
        for m in MergeMethod::ALL {
            assert_eq!(MergeMethod::parse(m.as_str()), Some(m));
        }
        assert_eq!(MergeMethod::parse("manually-merged"), None);
        assert_eq!(MergeMethod::parse("Squash"), None);
    }
}
