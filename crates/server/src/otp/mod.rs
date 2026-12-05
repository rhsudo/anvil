//! OTP-style actors on tokio (`.ai/otp-actors/spec.md`): [`gen_server`] and [`supervisor`], and the [`Root`] of the
//! tree. Anvil's one deviation at the top: a root that gives up turns health failed and the process keeps running.

pub mod gen_server;
pub mod supervisor;

use tokio::sync::{oneshot, watch};

pub use gen_server::{
    CallError, Ctx, DEFAULT_TIMEOUT, Flow, GenServer, Handle, INFINITY, Reason, ReplyOf, ReplyTo,
    Request,
};

/// A server's `Call` enum from its message structs: each variant carries the message and a `ReplyTo` of its own
/// reply type, and each struct becomes a [`Request`] for the server (`handle.send(Count).await` is a `u32`). A
/// timeout is optional (`Count => u32, timeout = INFINITY;`).
///
/// ```
/// use anvil_server::otp::{Ctx, Flow, GenServer};
/// struct Count;
/// struct Server;
/// anvil_server::requests!(Server, Call { Count => u32; });
/// impl GenServer for Server {
///     type Args = ();
///     type Call = Call;
///     type Cast = ();
///     type Info = ();
///     async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
///         Ok(Server)
///     }
///     async fn handle_call(&mut self, msg: Call, _: &Ctx<Self>) -> Flow {
///         let Call::Count(Count, from) = msg;
///         from.reply(7);
///         Flow::Continue
///     }
/// }
/// ```
///
/// Answering with another type does not compile:
///
/// ```compile_fail
/// use anvil_server::otp::{Ctx, Flow, GenServer};
/// struct Count;
/// struct Server;
/// anvil_server::requests!(Server, Call { Count => u32; });
/// impl GenServer for Server {
///     type Args = ();
///     type Call = Call;
///     type Cast = ();
///     type Info = ();
///     async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
///         Ok(Server)
///     }
///     async fn handle_call(&mut self, msg: Call, _: &Ctx<Self>) -> Flow {
///         let Call::Count(Count, from) = msg;
///         from.reply("seven");
///         Flow::Continue
///     }
/// }
/// ```
#[macro_export]
macro_rules! requests {
    ($server:ty, $call:ident { $( $msg:ident => $out:ty $(, timeout = $t:expr)? );* $(;)? }) => {
        pub enum $call { $( $msg($msg, $crate::otp::ReplyTo<$out>), )* }
        $(
            impl $crate::otp::Request<$server> for $msg {
                type Out = $out;
                $( const TIMEOUT: std::time::Duration = $t; )?
                fn call(self, from: $crate::otp::ReplyTo<$out>) -> $call {
                    $call::$msg(self, from)
                }
            }
        )*
    };
}
pub use supervisor::{ChildSpec, Flags, Restart, Shutdown, Strategy, Supervisor};

/// The top supervisor. Never restarted: when it stops with a crash, [`Root::failed`] holds the reason.
pub struct Root {
    pub sup: Handle<Supervisor>,
    stop: Option<oneshot::Sender<()>>,
    failed: watch::Receiver<Option<String>>,
    done: watch::Receiver<bool>,
}

impl Root {
    pub async fn start(flags: Flags, children: Vec<ChildSpec>) -> Result<Self, String> {
        let sup = Handle::new();
        let running = gen_server::spawn(sup.clone(), (flags, children)).await?;
        let (failed_tx, failed) = watch::channel(None);
        let (done_tx, done) = watch::channel(false);
        let handle = sup.clone();
        tokio::spawn(async move {
            let reason = gen_server::reason_of(running.join.await);
            handle.stopped();
            if reason.is_crash() {
                failed_tx.send_replace(Some(reason.to_string()));
            }
            let _ = done_tx.send(true);
        });
        Ok(Self {
            sup,
            stop: Some(running.stop),
            failed,
            done,
        })
    }

    /// Why the tree gave up, once it has; `None` while it runs.
    pub fn failed(&self) -> watch::Receiver<Option<String>> {
        self.failed.clone()
    }

    /// Stops the tree: every supervisor stops its children in reverse start order.
    pub async fn shutdown(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        let _ = self.done.wait_for(|d| *d).await;
    }
}
