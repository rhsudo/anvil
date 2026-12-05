//! `supervisor`, after Erlang/OTP: starts children in order, restarts them by strategy within a restart intensity,
//! escalates past it, and stops them in reverse order. A supervisor is itself a [`GenServer`], so trees nest.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::sync::{oneshot, watch};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::gen_server::{self, CallResult, Ctx, Flow, GenServer, Handle, Reason, ReplyTo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// Always restarted.
    Permanent,
    /// Restarted only after a crash.
    Transient,
    /// Never restarted.
    Temporary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shutdown {
    /// Asked to stop, then aborted after this long (OTP's `brutal_kill` after the timeout).
    Timeout(Duration),
    BrutalKill,
    /// As long as it takes: for supervisors, whose children have their own timeouts.
    Infinity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    OneForOne,
    OneForAll,
    RestForOne,
}

/// Strategy and intensity: more than `intensity` restarts within `period` stops the supervisor.
#[derive(Clone, Copy, Debug)]
pub struct Flags {
    pub strategy: Strategy,
    pub intensity: usize,
    pub period: Duration,
}

impl Default for Flags {
    /// OTP's defaults: `one_for_one`, 1 restart in 5 s.
    fn default() -> Self {
        Self {
            strategy: Strategy::OneForOne,
            intensity: 1,
            period: Duration::from_secs(5),
        }
    }
}

type Start = Arc<dyn Fn() -> BoxFuture<'static, Result<gen_server::Running, String>> + Send + Sync>;

/// How to start a child, and what to do when it ends.
#[derive(Clone)]
pub struct ChildSpec {
    pub id: String,
    pub restart: Restart,
    pub shutdown: Shutdown,
    start: Start,
    /// Marks the child's handle stopped when it will not come back.
    stopped: Arc<dyn Fn() + Send + Sync>,
}

impl ChildSpec {
    /// A permanent worker with a 5 s shutdown.
    pub fn worker<S: GenServer>(id: impl Into<String>, handle: &Handle<S>, args: S::Args) -> Self {
        let (start, stop) = (handle.clone(), handle.clone());
        Self {
            id: id.into(),
            restart: Restart::Permanent,
            shutdown: Shutdown::Timeout(Duration::from_secs(5)),
            start: Arc::new(move || Box::pin(gen_server::spawn(start.clone(), args.clone()))),
            stopped: Arc::new(move || stop.stopped()),
        }
    }

    /// A permanent child supervisor with an infinite shutdown.
    pub fn supervisor(
        id: impl Into<String>,
        handle: &Handle<Supervisor>,
        flags: Flags,
        children: Vec<ChildSpec>,
    ) -> Self {
        Self::worker(id, handle, (flags, children)).shutdown(Shutdown::Infinity)
    }

    pub fn restart(mut self, restart: Restart) -> Self {
        self.restart = restart;
        self
    }

    pub fn shutdown(mut self, shutdown: Shutdown) -> Self {
        self.shutdown = shutdown;
        self
    }
}

/// A running child. `generation` tells a current exit from one this supervisor caused or already handled.
struct Child {
    spec: ChildSpec,
    generation: u64,
    stop: Option<oneshot::Sender<()>>,
    abort: AbortHandle,
    exited: watch::Receiver<bool>,
}

pub struct Supervisor {
    flags: Flags,
    children: Vec<Child>,
    restarts: VecDeque<Instant>,
    generation: u64,
}

pub enum Call {
    StartChild(ChildSpec),
    TerminateChild(String),
    WhichChildren,
}

pub enum Reply {
    Started(Result<(), String>),
    Terminated(Result<(), String>),
    Children(Vec<String>),
}

pub enum Info {
    Exit {
        id: String,
        generation: u64,
        reason: Reason,
    },
}

impl Supervisor {
    async fn start_child(&mut self, spec: ChildSpec, me: &Ctx<Self>) -> Result<Child, String> {
        let running = (spec.start)().await?;
        self.generation += 1;
        let generation = self.generation;
        let (done_tx, exited) = watch::channel(false);
        let abort = running.join.abort_handle();
        let (id, handle) = (spec.id.clone(), me.handle());
        tokio::spawn(async move {
            let reason = gen_server::reason_of(running.join.await);
            let _ = done_tx.send(true);
            let _ = handle.info(Info::Exit {
                id,
                generation,
                reason,
            });
        });
        Ok(Child {
            spec,
            generation,
            stop: Some(running.stop),
            abort,
            exited,
        })
    }

    /// False when this restart is one too many.
    fn note_restart(&mut self) -> bool {
        let now = Instant::now();
        self.restarts.push_back(now);
        while self
            .restarts
            .front()
            .is_some_and(|t| now.duration_since(*t) > self.flags.period)
        {
            self.restarts.pop_front();
        }
        self.restarts.len() <= self.flags.intensity
    }

    /// Restarts after child `i` exited, by strategy. A child that fails to start counts as another restart.
    async fn restart(&mut self, mut i: usize, me: &Ctx<Self>) -> Result<(), Reason> {
        loop {
            if !self.note_restart() {
                let Flags {
                    intensity, period, ..
                } = self.flags;
                return Err(Reason::Error(format!(
                    "reached max restart intensity ({intensity} in {period:?}) after {} exited",
                    self.children[i].spec.id
                )));
            }
            let n = self.children.len();
            let range = match self.flags.strategy {
                Strategy::OneForOne => i..i + 1,
                Strategy::OneForAll => 0..n,
                Strategy::RestForOne => i..n,
            };
            for j in range.clone().rev() {
                if j != i {
                    stop(&mut self.children[j]).await;
                }
            }
            // Siblings stopped by the strategy are restarted unless temporary (OTP removes those).
            let mut failed = None;
            let mut j = range.start;
            let mut end = range.end;
            while j < end {
                if j != i && self.children[j].spec.restart == Restart::Temporary {
                    (self.children.remove(j).spec.stopped)();
                    end -= 1;
                    if j < i {
                        i -= 1;
                    }
                    continue;
                }
                match self.start_child(self.children[j].spec.clone(), me).await {
                    Ok(c) => self.children[j] = c,
                    Err(_) => {
                        failed = Some(j);
                        break;
                    }
                }
                j += 1;
            }
            match failed {
                None => return Ok(()),
                Some(j) => i = j,
            }
        }
    }
}

/// Asks a child to stop and waits by its shutdown rule, aborting it when that runs out.
async fn stop(c: &mut Child) {
    if let Some(s) = c.stop.take() {
        let _ = s.send(());
    }
    let mut exited = c.exited.clone();
    match c.spec.shutdown {
        Shutdown::BrutalKill => c.abort.abort(),
        Shutdown::Timeout(d) => {
            if tokio::time::timeout(d, exited.wait_for(|e| *e))
                .await
                .is_err()
            {
                c.abort.abort();
            }
        }
        Shutdown::Infinity => {}
    }
    let _ = c.exited.clone().wait_for(|e| *e).await;
}

impl GenServer for Supervisor {
    type Args = (Flags, Vec<ChildSpec>);
    type Call = Call;
    type Reply = Reply;
    type Cast = ();
    type Info = Info;

    /// Starts the children in order; when one fails, stops those started (in reverse) and fails.
    async fn init((flags, specs): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        let mut sup = Supervisor {
            flags,
            children: vec![],
            restarts: VecDeque::new(),
            generation: 0,
        };
        for spec in specs {
            let id = spec.id.clone();
            match sup.start_child(spec, me).await {
                Ok(c) => sup.children.push(c),
                Err(e) => {
                    sup.terminate(&Reason::Shutdown).await;
                    return Err(format!("{id} failed to start: {e}"));
                }
            }
        }
        Ok(sup)
    }

    async fn handle_call(
        &mut self,
        msg: Call,
        _from: ReplyTo<Reply>,
        me: &Ctx<Self>,
    ) -> CallResult<Reply> {
        CallResult::Reply(match msg {
            Call::StartChild(spec) => {
                Reply::Started(if self.children.iter().any(|c| c.spec.id == spec.id) {
                    Err(format!("{} is already a child", spec.id))
                } else {
                    self.start_child(spec, me)
                        .await
                        .map(|c| self.children.push(c))
                })
            }
            Call::TerminateChild(id) => {
                Reply::Terminated(match self.children.iter().position(|c| c.spec.id == id) {
                    Some(i) => {
                        let mut c = self.children.remove(i);
                        stop(&mut c).await;
                        (c.spec.stopped)();
                        Ok(())
                    }
                    None => Err(format!("{id} is not a child")),
                })
            }
            Call::WhichChildren => {
                Reply::Children(self.children.iter().map(|c| c.spec.id.clone()).collect())
            }
        })
    }

    async fn handle_info(&mut self, msg: Info, me: &Ctx<Self>) -> Flow {
        let Info::Exit {
            id,
            generation,
            reason,
        } = msg;
        let Some(i) = self
            .children
            .iter()
            .position(|c| c.spec.id == id && c.generation == generation)
        else {
            return Flow::Continue;
        };
        let again = match self.children[i].spec.restart {
            Restart::Permanent => true,
            Restart::Transient => reason.is_crash(),
            Restart::Temporary => false,
        };
        if !again {
            (self.children.remove(i).spec.stopped)();
            return Flow::Continue;
        }
        match self.restart(i, me).await {
            Ok(()) => Flow::Continue,
            Err(reason) => Flow::Stop(reason),
        }
    }

    /// Stops every child in reverse start order.
    async fn terminate(&mut self, _reason: &Reason) {
        while let Some(mut c) = self.children.pop() {
            stop(&mut c).await;
            (c.spec.stopped)();
        }
    }
}

impl Handle<Supervisor> {
    pub async fn start_child(&self, spec: ChildSpec) -> Result<(), String> {
        match self.call(Call::StartChild(spec)).await {
            Ok(Reply::Started(r)) => r,
            Ok(_) => unreachable!("StartChild replies Started"),
            Err(e) => Err(e.to_string()),
        }
    }

    pub async fn terminate_child(&self, id: &str) -> Result<(), String> {
        match self.call(Call::TerminateChild(id.to_owned())).await {
            Ok(Reply::Terminated(r)) => r,
            Ok(_) => unreachable!("TerminateChild replies Terminated"),
            Err(e) => Err(e.to_string()),
        }
    }

    pub async fn which_children(&self) -> Result<Vec<String>, String> {
        match self.call(Call::WhichChildren).await {
            Ok(Reply::Children(c)) => Ok(c),
            Ok(_) => unreachable!("WhichChildren replies Children"),
            Err(e) => Err(e.to_string()),
        }
    }
}
