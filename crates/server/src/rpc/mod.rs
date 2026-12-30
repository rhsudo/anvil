//! ConnectRPC controllers: translate requests into actor messages.

// The generated traits return `impl Encodable`; concrete message types are the documented way to implement them.
#![allow(refining_impl_trait)]

use std::time::Duration;

use crate::otp::Handle;
use connectrpc::{
    ConnectError, RequestContext, Response, ServiceRequest, ServiceResult, ServiceStream,
};
use futures::StreamExt;
use tokio_stream::wrappers::UnboundedReceiverStream;

use anvil_core::host_access::HostFailure;

use crate::actors::{
    AppError, AuthActor, ChangeSetting, Changed, ClearToken, Event, EventBus, GetAuth, GetSettings,
    SetToken, SettingsActor, Subscribe, UpdateSettings,
};
use crate::forge::Secret;
use crate::local;
use crate::proto::anvil::v1::*;
use crate::review::comments::{Comments, Op, Written};
use crate::review::hidden::hidden;
use crate::review::pr::{
    AskFix, GetChecks, GetCommit, GetCommits, GetFileParts, GetJobLog, GetMoves, GetPr, GetSummary,
    PrActor, RerunCheck, SetViewed,
};
use crate::review::pr_actions::{self as actions, PrActions, PrCandidates};
use crate::review::queue::{
    ClearFilter, EditFilters, Presets, QueueActor, Resync, SetMuted, SetStarred, Snooze,
    UndoSnooze, Unsnooze, ViewAction, filters_from_proto,
};
use crate::review::since::GetSinceRead;
use anvil_core::code::semantic_noise::{NO_NOISE_FILTER, NoiseFilter};

fn internal(e: impl std::fmt::Display) -> ConnectError {
    ConnectError::internal(e.to_string())
}

/// A server that is not running (restarting, or the tree gave up): the caller may try again.
fn unavailable(e: crate::otp::CallError) -> ConnectError {
    ConnectError::unavailable(e.to_string())
}

fn app_error(e: AppError) -> ConnectError {
    match e {
        AppError::Invalid(m) => ConnectError::invalid_argument(m),
        AppError::Precondition(m) => ConnectError::failed_precondition(m),
        AppError::Db(e) => internal(e),
        AppError::Host(m, f) => match f {
            HostFailure::Unauthorized => ConnectError::unauthenticated(m),
            HostFailure::Forbidden { .. } => ConnectError::permission_denied(m),
            HostFailure::NotFound => ConnectError::not_found(m),
            HostFailure::Network | HostFailure::Other(_) => ConnectError::unavailable(m),
        },
    }
}

mod access;
mod agent;
mod ai_review;
mod auth;
mod files;
mod goal;
mod guide;
mod health;
mod inbox;
mod issue;
mod local_svc;
mod overview;
mod pair;
mod pr;
mod push;
mod queue;
mod search;
mod settings;
mod terminal;
mod work;
mod workbench;

pub use access::*;
pub use agent::*;
pub use ai_review::*;
pub use auth::*;
pub use files::*;
pub use goal::*;
pub use guide::*;
pub use health::*;
pub use inbox::*;
pub use issue::*;
pub use local_svc::*;
pub use overview::*;
pub use pair::*;
pub use pr::*;
pub use push::*;
pub use queue::*;
pub use search::*;
pub use settings::*;
pub use terminal::*;
pub use work::*;
pub use workbench::*;
