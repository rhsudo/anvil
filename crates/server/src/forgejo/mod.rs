//! Forgejo: the API adapter and sync.

pub mod host;
pub mod sync;

pub use crate::forge::job_logs;
pub use host::Client;
