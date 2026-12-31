//! The server's integration tests in one binary: one link and one copy of every dependency, not one per file. A
//! test that changes the process's environment (HOME, ANVIL_PI, tokens) keeps a binary of its own: `agent`, `cli_dirs`
//! and `workbench` beside this folder.

#[path = "../support/mod.rs"]
mod support;
// Core's syntax-scope fixture, shared by the modules that read a PR's code: one copy in the binary.
#[path = "../../../core/tests/support/syntax_scope_fixture.rs"]
mod syntax_scope_fixture;

mod access;
mod ai_review;
mod api;
mod auth;
mod base_ci;
mod briefings;
mod causes;
mod checks;
mod ci;
mod code_search;
mod comments;
mod commits;
mod editor_mcp;
mod files;
mod fix_check;
mod flags;
mod goals;
mod group_prs;
mod guide;
mod illustration_check;
mod illustrations;
mod inbox;
mod ipc;
mod issue_work;
mod issues;
mod less_to_read;
mod live;
mod local;
mod local_goal_flow;
mod local_prs;
mod milestones;
mod notify;
mod otp;
mod overview;
mod pair;
mod pair_mode;
mod phases;
mod pr;
mod pr_actions;
mod push;
mod queue;
mod quiet_mode;
mod quiet_moves;
mod repositories;
mod search;
mod session_tools;
mod settings;
mod since_read;
mod socket;
mod stalled_model;
mod stats;
mod structure;
mod summary;
mod sync;
mod terminals;
mod turns;
mod viewed;
mod work_queue;
