//! A PR's diff: files, lines, gaps, hunk scopes, file kinds, lock files, quiet changes, what always shows, what changed inside a line and what was viewed.

pub mod file_kinds;
pub mod files;
pub mod gaps;
pub mod git_lfs;
pub mod hunk_scopes;
pub mod lines;
pub mod lock_summary;
pub mod quiet_changes;
pub mod safety;
pub mod show_scope;
pub mod since_read;
pub mod size;
pub mod token_marks;
pub mod tree_viewed_files;
pub mod viewed;
