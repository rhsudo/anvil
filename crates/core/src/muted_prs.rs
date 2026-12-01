//! Ported from the donor's `lib/muted-prs.ts`. `isMutedReview` filters saved explanations and arrives with G7.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::workbench::{PrState, ReviewMember, ReviewSubject};

/// The fields the Muted and Snoozed lists show. The full PR stays in storage for an unmute.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSummary {
    pub url: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: PrState,
    pub merged: bool,
    pub is_draft: bool,
}

pub fn summary_of(m: &ReviewMember) -> PrSummary {
    PrSummary {
        url: m.url.clone(),
        repo: m.repo.clone(),
        number: m.number,
        title: m.title.clone(),
        author: m.author.clone(),
        state: m.state,
        merged: m.merged,
        is_draft: m.is_draft,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutedPr {
    pub member: PrSummary,
    pub muted_at: String,
}

/// The subject without its muted PRs; `None` when every PR is muted.
pub fn without_muted_members(
    subject: &ReviewSubject,
    urls: &HashSet<String>,
) -> Option<ReviewSubject> {
    let members: Vec<ReviewMember> = subject
        .members
        .iter()
        .filter(|m| !urls.contains(&m.url))
        .cloned()
        .collect();
    if members.is_empty() {
        return None;
    }
    if members.len() == subject.members.len() {
        return Some(subject.clone());
    }
    Some(ReviewSubject {
        title: subject
            .name
            .clone()
            .unwrap_or_else(|| subject.title.clone()),
        members,
        warnings: vec![],
        ..subject.clone()
    })
}
