//! `gen_server`, after Erlang/OTP: one task owns a server's state and handles one message at a time. Callers hold a
//! [`Handle`], which stays valid across restarts (OTP's registered name). See `.ai/otp-actors/spec.md`.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinError, JoinHandle};

/// OTP's default call timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// OTP's `infinity`: for calls whose reply waits on the network, which its own client timeouts bound.
pub const INFINITY: Duration = Duration::MAX;

/// A typed request: one variant of a server's `Call`, carrying a `ReplyTo` of this request's own reply type, so a
/// handler that answers with the wrong type does not compile. This is the Erlang client function
/// (`get_pr(Pid, Key) -> gen_server:call(Pid, {get_pr, Key})`), written once per message by
/// [`requests!`](crate::requests). Every call is a request: `handle_call` answers through the port inside the message,
/// at once or later (OTP's `noreply` then `gen_server:reply`).
pub trait Request<S: GenServer>: Sized {
    type Out: Send + 'static;
    const TIMEOUT: Duration = DEFAULT_TIMEOUT;
    fn call(self, from: ReplyTo<Self::Out>) -> S::Call;
}

/// The reply port of request `M` to server `S`.
pub type ReplyOf<S, M> = ReplyTo<<M as Request<S>>::Out>;

/// Why a server stopped. `Error` is a crash: a panic, a failed `init`, or a handler's `Stop(Reason::Error(..))`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    Normal,
    Shutdown,
    Error(String),
    /// OTP's `noproc`, in a `Down` only: the monitored server was not running when the monitor was set.
    NoProc,
}

impl Reason {
    pub fn is_crash(&self) -> bool {
        matches!(self, Reason::Error(_))
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Normal => f.write_str("normal"),
            Reason::Shutdown => f.write_str("shutdown"),
            Reason::Error(e) => f.write_str(e),
            Reason::NoProc => f.write_str("noproc"),
        }
    }
}

/// What a caller gets instead of a reply: OTP's `noproc`, `timeout`, and the exit of the server it called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallError {
    /// No server is running under this handle, and none is being restarted.
    NoProc,
    Timeout,
    /// The server stopped (or dropped the request) before replying.
    Stopped,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CallError::NoProc => "the server is not running",
            CallError::Timeout => "the server did not reply in time",
            CallError::Stopped => "the server stopped before replying",
        })
    }
}

/// What a handler returns. OTP's `{reply, R, S}` and `{stop, Reason, R, S}` are a reply through the message's
/// [`ReplyTo`] and then `Continue` or `Stop`.
pub enum Flow {
    Continue,
    Stop(Reason),
}

/// The behaviour. Handlers run one at a time; a long wait belongs in a monitored task or a deferred reply, never in a
/// handler, because nothing else is handled meanwhile.
pub trait GenServer: Sized + Send + 'static {
    /// What `init` needs; cloned for every (re)start.
    type Args: Clone + Send + Sync + 'static;
    type Call: Send + 'static;
    type Cast: Send + 'static;
    type Info: Send + 'static;

    fn init(args: Self::Args, me: &Ctx<Self>) -> impl Future<Output = Result<Self, String>> + Send;

    fn handle_call(&mut self, msg: Self::Call, me: &Ctx<Self>)
    -> impl Future<Output = Flow> + Send;

    fn handle_cast(
        &mut self,
        _msg: Self::Cast,
        _me: &Ctx<Self>,
    ) -> impl Future<Output = Flow> + Send {
        async { Flow::Continue }
    }

    fn handle_info(
        &mut self,
        _msg: Self::Info,
        _me: &Ctx<Self>,
    ) -> impl Future<Output = Flow> + Send {
        async { Flow::Continue }
    }

    /// Runs on a handler's `Stop` and on shutdown, not after a panic.
    fn terminate(&mut self, _reason: &Reason) -> impl Future<Output = ()> + Send {
        async {}
    }
}

/// OTP's `From`: where a call's reply goes, typed by its request. Keep or clone it to reply later; the first reply wins.
/// When every clone is dropped unreplied, the caller gets [`CallError::Stopped`].
pub struct ReplyTo<R>(Arc<Mutex<Option<oneshot::Sender<R>>>>);

impl<R> Clone for ReplyTo<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R> ReplyTo<R> {
    fn channel() -> (Self, oneshot::Receiver<R>) {
        let (tx, rx) = oneshot::channel();
        (Self(Arc::new(Mutex::new(Some(tx)))), rx)
    }

    pub fn reply(&self, r: R) {
        if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(r);
        }
    }
}

pub(crate) enum Envelope<S: GenServer> {
    Call(S::Call),
    Cast(S::Cast),
    Info(S::Info),
}

/// Where a handle's messages go now.
pub(crate) enum State<S: GenServer> {
    /// Starting, crashed or restarting: calls wait for `Up` until their timeout.
    Down,
    Up(mpsc::UnboundedSender<Envelope<S>>),
    /// Not running and not coming back: calls fail at once with `NoProc`.
    Stopped,
}

impl<S: GenServer> Clone for State<S> {
    fn clone(&self) -> Self {
        match self {
            State::Down => State::Down,
            State::Up(tx) => State::Up(tx.clone()),
            State::Stopped => State::Stopped,
        }
    }
}

/// The way to a server, valid across its restarts. Make it before the tree starts and give it to the child spec.
pub struct Handle<S: GenServer> {
    slot: Arc<watch::Sender<State<S>>>,
    /// How many runs have ended, and why the last one did: what monitors wait on.
    exits: Arc<watch::Sender<(u64, Option<Reason>)>>,
}

impl<S: GenServer> Clone for Handle<S> {
    fn clone(&self) -> Self {
        Self {
            slot: self.slot.clone(),
            exits: self.exits.clone(),
        }
    }
}

impl<S: GenServer> Default for Handle<S> {
    fn default() -> Self {
        Self {
            slot: Arc::new(watch::Sender::new(State::Stopped)),
            exits: Arc::new(watch::Sender::new((0, None))),
        }
    }
}

impl<S: GenServer> Handle<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// `gen_server:call` with the request's own timeout (5 s unless `requests!` says otherwise).
    pub async fn send<M: Request<S>>(&self, msg: M) -> Result<M::Out, CallError> {
        self.send_timeout(msg, M::TIMEOUT).await
    }

    /// `gen_server:call/3`. A late reply after a timeout is dropped; the server is not interrupted.
    pub async fn send_timeout<M: Request<S>>(
        &self,
        msg: M,
        timeout: Duration,
    ) -> Result<M::Out, CallError> {
        let (from, rx) = ReplyTo::channel();
        let attempt = async {
            self.deliver(Envelope::Call(msg.call(from))).await?;
            rx.await.map_err(|_| CallError::Stopped)
        };
        tokio::time::timeout(timeout, attempt)
            .await
            .unwrap_or(Err(CallError::Timeout))
    }

    /// `gen_server:cast`: never waits. A server that is down loses it, as a message to a dead process is lost.
    pub fn cast(&self, msg: impl Into<S::Cast>) -> Result<(), CallError> {
        self.send_now(Envelope::Cast(msg.into()))
    }

    /// `Pid ! Msg`: an info message from outside the server.
    pub fn info(&self, msg: S::Info) -> Result<(), CallError> {
        self.send_now(Envelope::Info(msg))
    }

    fn send_now(&self, env: Envelope<S>) -> Result<(), CallError> {
        match &*self.slot.borrow() {
            State::Up(tx) => tx.send(env).map_err(|_| CallError::NoProc),
            State::Down | State::Stopped => Err(CallError::NoProc),
        }
    }

    /// Waits while the server is down (being restarted); the caller's timeout bounds it.
    async fn deliver(&self, mut env: Envelope<S>) -> Result<(), CallError> {
        let mut sub = self.slot.subscribe();
        loop {
            let state = sub.borrow_and_update().clone();
            match state {
                State::Stopped => return Err(CallError::NoProc),
                State::Up(tx) => match tx.send(env) {
                    Ok(()) => return Ok(()),
                    // It just exited; its supervisor is deciding.
                    Err(e) => env = e.0,
                },
                State::Down => {}
            }
            if sub.changed().await.is_err() {
                return Err(CallError::NoProc);
            }
        }
    }

    pub(crate) fn stopped(&self) {
        self.slot.send_replace(State::Stopped);
    }
}

/// A server's view of itself while it runs: its handle, timers and monitors. Bound to this run: a timer set before a
/// restart never reaches the restarted server (OTP timers die with their process).
pub struct Ctx<S: GenServer> {
    tx: mpsc::UnboundedSender<Envelope<S>>,
    handle: Handle<S>,
}

impl<S: GenServer> Ctx<S> {
    pub fn handle(&self) -> Handle<S> {
        self.handle.clone()
    }

    /// An info message to itself, handled after what is already in the mailbox.
    pub fn info(&self, msg: S::Info) {
        let _ = self.tx.send(Envelope::Info(msg));
    }

    /// `erlang:send_after`.
    pub fn send_after(&self, after: Duration, msg: S::Info) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Envelope::Info(msg));
        });
    }

    /// A worker answers the call (OTP's `gen_server:reply(From, R)` from another process), for work that changes no
    /// state. A panic in it drops the reply: the caller gets `Stopped`.
    pub fn reply_later<R: Send + 'static>(
        &self,
        from: ReplyTo<R>,
        work: impl Future<Output = R> + Send + 'static,
    ) {
        tokio::spawn(async move { from.reply(work.await) });
    }

    /// `erlang:monitor` on a task: when it ends (returns, panics or is aborted), `down` makes the info message.
    pub fn monitor<T: Send + 'static>(
        &self,
        task: JoinHandle<T>,
        down: impl FnOnce(Result<T, Reason>) -> S::Info + Send + 'static,
    ) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let got = task.await.map_err(reason_of_join);
            let _ = tx.send(Envelope::Info(down(got)));
        });
    }
}

impl<S: GenServer> Ctx<S> {
    /// `erlang:monitor(process, Name)`: when the server now running under `server` ends, `down` makes the info
    /// message from why it ended (a panic, a kill, a `Stop`, a shutdown). A server that is not running gets
    /// `Reason::NoProc` at once. One message per monitor, for the run it was set on: a restart does not fire it again.
    pub fn monitor_server<T: GenServer>(
        &self,
        server: &Handle<T>,
        down: impl FnOnce(Reason) -> S::Info + Send + 'static,
    ) {
        let mut exits = server.exits.subscribe();
        let seen = exits.borrow_and_update().0;
        let up = matches!(&*server.slot.borrow(), State::Up(_));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let reason = if !up {
                Reason::NoProc
            } else {
                match exits.wait_for(|(n, _)| *n > seen).await {
                    Ok(e) => e.1.clone().unwrap_or(Reason::Normal),
                    // Every handle is gone: nobody can be told.
                    Err(_) => return,
                }
            };
            // Fails only when the monitoring server has ended: nobody is left to tell.
            let _ = tx.send(Envelope::Info(down(reason)));
        });
    }
}

/// A started server, as its supervisor holds it. `abort` kills the server itself; `join` ends after its monitors
/// have been told why it ended.
pub(crate) struct Running {
    pub(crate) join: JoinHandle<Reason>,
    pub(crate) abort: tokio::task::AbortHandle,
    pub(crate) stop: oneshot::Sender<()>,
}

/// `start_link`: returns once `init` has finished. A failed or panicking `init` is an error and leaves the handle as it
/// was: a new handle stays stopped (`NoProc`); a crashed one stays down until its supervisor retries or gives up.
pub(crate) async fn spawn<S: GenServer>(
    handle: Handle<S>,
    args: S::Args,
) -> Result<Running, String> {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (stop_tx, stop_rx) = oneshot::channel();
    let exits = handle.exits.clone();
    let server = tokio::spawn(run::<S>(handle, args, ready_tx, stop_rx));
    let abort = server.abort_handle();
    // The reason is known only out here, where a panic or a kill is seen too.
    let join = tokio::spawn(async move {
        let reason = reason_of(server.await);
        exits.send_modify(|(n, last)| {
            *n += 1;
            *last = Some(reason.clone());
        });
        reason
    });
    match ready_rx.await {
        Ok(Ok(())) => Ok(Running {
            join,
            abort,
            stop: stop_tx,
        }),
        Ok(Err(e)) => {
            let _ = join.await;
            Err(e)
        }
        Err(_) => Err(reason_of(join.await).to_string()),
    }
}

/// Marks the handle down when the server's task ends, panics included; its supervisor then sets it up or stopped.
struct DownOnExit<S: GenServer>(Arc<watch::Sender<State<S>>>);

impl<S: GenServer> Drop for DownOnExit<S> {
    fn drop(&mut self) {
        self.0.send_modify(|s| {
            if !matches!(s, State::Stopped) {
                *s = State::Down;
            }
        });
    }
}

async fn run<S: GenServer>(
    handle: Handle<S>,
    args: S::Args,
    ready: oneshot::Sender<Result<(), String>>,
    mut stop: oneshot::Receiver<()>,
) -> Reason {
    let slot = handle.slot.clone();
    let _down = DownOnExit(slot.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let me = Ctx {
        tx: tx.clone(),
        handle,
    };
    let mut server = match S::init(args, &me).await {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Reason::Error(e);
        }
    };
    slot.send_replace(State::Up(tx));
    let _ = ready.send(Ok(()));
    let reason = loop {
        // A shutdown is seen between messages, never in the middle of a handler.
        let env = tokio::select! {
            biased;
            _ = &mut stop => break Reason::Shutdown,
            env = rx.recv() => env,
        };
        // `me` holds a sender, so the mailbox never closes while this runs.
        let Some(env) = env else { break Reason::Normal };
        let flow = match env {
            Envelope::Call(msg) => server.handle_call(msg, &me).await,
            Envelope::Cast(msg) => server.handle_cast(msg, &me).await,
            Envelope::Info(msg) => server.handle_info(msg, &me).await,
        };
        if let Flow::Stop(reason) = flow {
            break reason;
        }
    };
    // New calls wait for a restart (or fail when none comes) instead of queueing behind `terminate`.
    slot.send_modify(|s| {
        if matches!(s, State::Up(_)) {
            *s = State::Down;
        }
    });
    server.terminate(&reason).await;
    reason
}

pub(crate) fn reason_of(r: Result<Reason, JoinError>) -> Reason {
    r.unwrap_or_else(reason_of_join)
}

fn reason_of_join(e: JoinError) -> Reason {
    match e.try_into_panic() {
        Ok(p) => Reason::Error(format!("panicked: {}", panic_message(&*p))),
        // OTP's `killed`: aborted after its shutdown timeout.
        Err(_) => Reason::Error("killed".into()),
    }
}

fn panic_message(p: &(dyn Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panicked".into())
}
