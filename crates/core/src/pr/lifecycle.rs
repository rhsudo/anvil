//! Ported from the donor's `lib/pr-lifecycle.ts` (the predicates the queue uses; the rest is G11).

use crate::workbench::{PrState, ReviewMember};

pub fn is_open_pr(member: &ReviewMember) -> bool {
    member.state == PrState::Open && !member.merged
}

/// Forgejo reported the PR merged or closed.
pub fn is_merged_or_closed_pr(member: &ReviewMember) -> bool {
    member.merged || member.state == PrState::Closed
}
