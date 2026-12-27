//! `gen_server`, after Erlang/OTP: one task owns a server's state and handles one message at a time. Callers hold a
//! [`Handle`], which stays valid across restarts (OTP's registered name). See `.ai/otp-actors/spec.md`.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinError, JoinHandle};

tokio::task_local! {
    /// The server whose task this is, by [`Handle::id`].
    static SERVING: usize;
}

/// OTP's default call timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// OTP's `infinity`: for calls whose reply waits on the network, which its own client timeouts bound.
pub const INFINITY: Duration = Duration::MAX;

/// A typed request: one variant of a server's `Call`, carrying a `ReplyTo` of this request's own reply type, so a
/// handler that answers with the wrong type does not compile. This is the Erlang client function
/// (`get_pr(Pid, Key) -> gen_server:call(Pid, {get_pr, Key})`), written once per message by
/// [`requests!`](crate::requests). Every call is a request, answered by the server's [`HandleCall`] impl for it with a
/// [`Reply`]: at once, or later (OTP's `noreply` then `gen_server:reply`).
pub trait Request<S: GenServer>: Sized {
    type Out: Send + 'static;
    const TIMEOUT: Duration = DEFAULT_TIMEOUT;
    fn call(self, from: ReplyTo<Self::Out>) -> S::Call;
}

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
    /// The server called itself: its own task is the one that would answer, so the call could never return.
    Deadlock,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CallError::NoProc => "the server is not running",
            CallError::Timeout => "the server did not reply in time",
            CallError::Stopped => "the server stopped before replying",
            CallError::Deadlock => "the server called itself",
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
    /// Built by [`requests!`](crate::requests): each request goes to its [`HandleCall`] impl.
    type Call: Calls<Self>;
    /// Built by [`casts!`](crate::casts): each message goes to its [`HandleCast`] impl.
    type Cast: Casts<Self>;
    type Info: Send + 'static;

    fn init(args: Self::Args, me: &Ctx<Self>) -> impl Future<Output = Result<Self, String>> + Send;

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

/// `handle_call` for request `M`: one impl per request, so a request without a handler does not compile, and the
/// reply is `M`'s own type.
pub trait HandleCall<M: Request<Self>>: GenServer {
    fn handle_call(
        &mut self,
        msg: M,
        me: &Ctx<Self>,
    ) -> impl Future<Output = Reply<Self, M>> + Send;
}

/// `handle_cast` for message `M`: one impl per cast.
pub trait HandleCast<M>: GenServer {
    fn handle_cast(&mut self, msg: M, me: &Ctx<Self>) -> impl Future<Output = Flow> + Send;
}

/// A server's `Call` enum, sending each variant to its handler. Written by [`requests!`](crate::requests), never by
/// hand.
pub trait Calls<S: GenServer>: Send + 'static {
    /// The request's name, for the slow-handler log.
    fn name(&self) -> &'static str;
    fn dispatch(self, server: &mut S, me: &Ctx<S>) -> impl Future<Output = Flow> + Send;
}

/// A server's `Cast` enum, sending each variant to its handler. Written by [`casts!`](crate::casts), never by hand.
pub trait Casts<S: GenServer>: Send + 'static {
    /// The cast's name, for the slow-handler log.
    fn name(&self) -> &'static str;
    fn dispatch(self, server: &mut S, me: &Ctx<S>) -> impl Future<Output = Flow> + Send;
}

type Work<R> = Pin<Box<dyn Future<Output = R> + Send>>;
type Then<S, R> = Box<dyn FnOnce(&mut S) -> R + Send>;
type Keep<S, R> = Box<dyn FnOnce(&mut S, ReplyTo<R>) + Send>;

/// How a handler answers request `M`: OTP's `{reply, R, State}`, `{stop, Reason, R, State}` and `{noreply, State}`
/// (with the reply sent later by a worker, by the server after a worker, or by another message). Every way ends in
/// an `M::Out`, or the caller gets `Stopped` (a panic, a kept port dropped).
pub struct Reply<S: GenServer, M: Request<S>>(Answer<S, M::Out>);

enum Answer<S, R> {
    Now(R, Option<Reason>),
    Off(Work<R>),
    Then(Work<Then<S, R>>),
    Hold(Keep<S, R>),
}

impl<S: GenServer, M: Request<S>> Reply<S, M> {
    /// `{reply, R, State}`.
    pub fn now(r: M::Out) -> Self {
        Self(Answer::Now(r, None))
    }

    /// `{stop, Reason, R, State}`: replies, then the server stops.
    pub fn stop(r: M::Out, reason: Reason) -> Self {
        Self(Answer::Now(r, Some(reason)))
    }

    /// Work that changes no state, answered from a worker (`gen_server:reply` from another process).
    pub fn off(work: impl Future<Output = M::Out> + Send + 'static) -> Self {
        Self(Answer::Off(Box::pin(work)))
    }

    /// Work off the loop whose result the server applies in its loop: the step it returns runs with the state, one
    /// message like any other, and its value is the reply.
    pub fn then<F>(work: impl Future<Output = F> + Send + 'static) -> Self
    where
        F: FnOnce(&mut S) -> M::Out + Send + 'static,
    {
        Self(Answer::Then(Box::pin(async move {
            Box::new(work.await) as Then<S, M::Out>
        })))
    }

    /// `{noreply, State}`: `keep` stores the port, and another message answers through it.
    pub fn hold(keep: impl FnOnce(&mut S, ReplyTo<M::Out>) + Send + 'static) -> Self {
        Self(Answer::Hold(Box::new(keep)))
    }

    /// Sends the answer through the request's port; used by [`requests!`](crate::requests) only.
    #[doc(hidden)]
    pub fn answer(self, from: ReplyTo<M::Out>, server: &mut S, me: &Ctx<S>) -> Flow {
        match self.0 {
            Answer::Now(r, stop) => {
                from.reply(r);
                stop.map_or(Flow::Continue, Flow::Stop)
            }
            Answer::Off(work) => {
                tokio::spawn(async move { from.reply(work.await) });
                Flow::Continue
            }
            Answer::Then(work) => {
                let (job, tx) = (tokio::spawn(work), me.tx.clone());
                tokio::spawn(async move {
                    // A panic in the work drops `from`: the caller gets `Stopped`.
                    if let Ok(then) = job.await {
                        let step: Step<S> = Box::new(move |s: &mut S| from.reply(then(s)));
                        // Fails only when this run has ended: `from` drops with the step, and the caller gets
                        // `Stopped`.
                        let _ = tx.send(Envelope::Step(step));
                    }
                });
                Flow::Continue
            }
            Answer::Hold(keep) => {
                keep(server, from);
                Flow::Continue
            }
        }
    }
}

type Step<S> = Box<dyn FnOnce(&mut S) + Send>;

/// OTP's `From`: where a call's reply goes, typed by its request. Keep or clone it to reply later; the first reply wins.
/// When every clone is dropped unreplied, the caller gets [`CallError::Stopped`].
pub struct ReplyTo<R>(Arc<Mutex<Option<oneshot::Sender<R>>>>);

impl<R> Clone for ReplyTo<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R> ReplyTo<R> {
    pub(crate) fn channel() -> (Self, oneshot::Receiver<R>) {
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
    /// The in-loop step of a [`Reply::then`].
    Step(Step<S>),
}

impl<S: GenServer> Envelope<S> {
    fn name(&self) -> &'static str {
        match self {
            Self::Call(m) => m.name(),
            Self::Cast(m) => m.name(),
            Self::Info(_) => "an info message",
            Self::Step(_) => "a reply's step",
        }
    }
}

/// A handler this slow holds up every message queued behind it, long enough for the reader to notice: it is logged.
const SLOW: std::time::Duration = std::time::Duration::from_millis(200);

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
        if SERVING.try_with(|id| *id == self.id()).unwrap_or(false) {
            return Err(CallError::Deadlock);
        }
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

    /// Which server this handle names: the same for every clone, across restarts.
    fn id(&self) -> usize {
        Arc::as_ptr(&self.slot) as usize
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
    // Everything the server's own task runs (`init`, handlers, `terminate`) is marked as that server's, so a call
    // to itself fails at once. Work it hands off (`Reply::off`, `then`, spawned tasks) runs in other tasks.
    let id = handle.id();
    let server = tokio::spawn(SERVING.scope(id, run::<S>(handle, args, ready_tx, stop_rx)));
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
struct DownOnExit<S: GenServer> {
    slot: Arc<watch::Sender<State<S>>>,
    /// Its first start, not over yet: ending now, it never ran, so the handle is stopped and no call waits for it.
    first: bool,
}

impl<S: GenServer> Drop for DownOnExit<S> {
    fn drop(&mut self) {
        self.slot.send_modify(|s| {
            if self.first {
                *s = State::Stopped;
            } else if !matches!(s, State::Stopped) {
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
    // It is starting: a call waits for it, also the first time, as while it restarts. Work its `init` spawned may
    // call it before `init` is over.
    let first = matches!(slot.send_replace(State::Down), State::Stopped);
    let mut down = DownOnExit {
        slot: slot.clone(),
        first,
    };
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
    down.first = false;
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
        let (name, began) = (env.name(), std::time::Instant::now());
        let flow = match env {
            Envelope::Call(msg) => msg.dispatch(&mut server, &me).await,
            Envelope::Cast(msg) => msg.dispatch(&mut server, &me).await,
            Envelope::Info(msg) => server.handle_info(msg, &me).await,
            Envelope::Step(step) => {
                step(&mut server);
                Flow::Continue
            }
        };
        // Everything behind it in the mailbox waited this long: name it, so a stalled caller can be traced.
        let took = began.elapsed();
        if took >= SLOW {
            eprintln!(
                "anvil: {} spent {} ms on {name}",
                std::any::type_name::<S>(),
                took.as_millis()
            );
        }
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
