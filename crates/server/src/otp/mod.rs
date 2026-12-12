//! OTP-style actors on tokio (`.ai/otp-actors/spec.md`): [`gen_server`] and [`supervisor`], and the [`Root`] of the
//! tree. Anvil's one deviation at the top: a root that gives up turns health failed and the process keeps running.

pub mod gen_server;
pub mod supervisor;

use tokio::sync::{oneshot, watch};

pub use gen_server::{
    CallError, Calls, Casts, Ctx, DEFAULT_TIMEOUT, Flow, GenServer, Handle, HandleCall, HandleCast,
    INFINITY, Reason, Reply, ReplyTo, Request,
};

/// A server's `Call` enum from its message structs, and its dispatch: each variant carries the message and a `ReplyTo`
/// of its own reply type, each struct becomes a [`Request`] for the server (`handle.send(Count).await` is a `u32`),
/// and each goes to the server's [`HandleCall`] impl for it. A timeout is optional (`Count => u32, timeout =
/// INFINITY;`).
///
/// ```
/// use anvil_server::otp::{Ctx, GenServer, HandleCall, Reply};
/// struct Count;
/// struct Server;
/// anvil_server::requests!(Server, Call { Count => u32; });
/// anvil_server::casts!(Server, Cast {});
/// impl GenServer for Server {
///     type Args = ();
///     type Call = Call;
///     type Cast = Cast;
///     type Info = ();
///     async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
///         Ok(Server)
///     }
/// }
/// impl HandleCall<Count> for Server {
///     async fn handle_call(&mut self, _: Count, _: &Ctx<Self>) -> Reply<Self, Count> {
///         Reply::now(7)
///     }
/// }
/// ```
///
/// Answering with another type does not compile:
///
/// ```compile_fail
/// use anvil_server::otp::{Ctx, GenServer, HandleCall, Reply};
/// struct Count;
/// struct Server;
/// anvil_server::requests!(Server, Call { Count => u32; });
/// anvil_server::casts!(Server, Cast {});
/// impl GenServer for Server {
///     type Args = ();
///     type Call = Call;
///     type Cast = Cast;
///     type Info = ();
///     async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
///         Ok(Server)
///     }
/// }
/// impl HandleCall<Count> for Server {
///     async fn handle_call(&mut self, _: Count, _: &Ctx<Self>) -> Reply<Self, Count> {
///         Reply::now("seven")
///     }
/// }
/// ```
///
/// Nor does a request without its handler:
///
/// ```compile_fail
/// use anvil_server::otp::{Ctx, GenServer, HandleCall, Reply};
/// struct Count;
/// struct Server;
/// anvil_server::requests!(Server, Call { Count => u32; });
/// anvil_server::casts!(Server, Cast {});
/// impl GenServer for Server {
///     type Args = ();
///     type Call = Call;
///     type Cast = Cast;
///     type Info = ();
///     async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
///         Ok(Server)
///     }
/// }
/// ```
#[macro_export]
macro_rules! requests {
    ($server:ty, $call:ident {}) => {
        pub enum $call {}
        impl $crate::otp::Calls<$server> for $call {
            fn name(&self) -> &'static str {
                match *self {}
            }
            async fn dispatch(self, _: &mut $server, _: &$crate::otp::Ctx<$server>) -> $crate::otp::Flow {
                match self {}
            }
        }
    };
    ($server:ty, $call:ident { $( $msg:ident => $out:ty $(, timeout = $t:expr)? );+ $(;)? }) => {
        // Boxed: a call is as small as a pointer, whatever its message carries.
        pub enum $call { $( $msg(Box<$msg>, $crate::otp::ReplyTo<$out>), )+ }
        $(
            impl $crate::otp::Request<$server> for $msg {
                type Out = $out;
                $( const TIMEOUT: std::time::Duration = $t; )?
                fn call(self, from: $crate::otp::ReplyTo<$out>) -> $call {
                    $call::$msg(Box::new(self), from)
                }
            }
        )+
        impl $crate::otp::Calls<$server> for $call {
            fn name(&self) -> &'static str {
                match self { $( $call::$msg(..) => stringify!($msg), )+ }
            }
            async fn dispatch(self, server: &mut $server, me: &$crate::otp::Ctx<$server>) -> $crate::otp::Flow {
                match self {
                    $( $call::$msg(m, from) =>
                        <$server as $crate::otp::HandleCall<$msg>>::handle_call(server, *m, me)
                            .await
                            .answer(from, server, me), )+
                }
            }
        }
    };
}

/// A server's `Cast` enum from its message structs, and its dispatch: `handle.cast(Add(2))` reaches the server's
/// [`HandleCast`] impl for `Add`. `Cast {}` is a server with no casts.
#[macro_export]
macro_rules! casts {
    ($server:ty, $cast:ident {}) => {
        pub enum $cast {}
        impl $crate::otp::Casts<$server> for $cast {
            fn name(&self) -> &'static str {
                match *self {}
            }
            async fn dispatch(self, _: &mut $server, _: &$crate::otp::Ctx<$server>) -> $crate::otp::Flow {
                match self {}
            }
        }
    };
    ($server:ty, $cast:ident { $( $msg:ident ),+ $(,)? }) => {
        pub enum $cast { $( $msg($msg), )+ }
        $(
            impl From<$msg> for $cast {
                fn from(m: $msg) -> Self {
                    $cast::$msg(m)
                }
            }
        )+
        impl $crate::otp::Casts<$server> for $cast {
            fn name(&self) -> &'static str {
                match self { $( $cast::$msg(..) => stringify!($msg), )+ }
            }
            async fn dispatch(self, server: &mut $server, me: &$crate::otp::Ctx<$server>) -> $crate::otp::Flow {
                match self {
                    $( $cast::$msg(m) =>
                        <$server as $crate::otp::HandleCast<$msg>>::handle_cast(server, m, me).await, )+
                }
            }
        }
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
