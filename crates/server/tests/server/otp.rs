//! The OTP module (`.ai/otp-actors/spec.md`, tests 1–10) on a small test server.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anvil_server::otp::{
    CallError, ChildSpec, Ctx, Flags, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY,
    Reason, Reply, ReplyTo, Restart, Root, Shutdown, Strategy, Supervisor,
};

type Log = Arc<Mutex<Vec<String>>>;

/// Counts, logs its init and terminate, and misbehaves on request.
struct Probe {
    name: String,
    log: Log,
    total: i64,
    kept: Option<ReplyTo<i64>>,
}

struct Get;
struct Sleep(Duration);
struct Defer;
struct DropDeferred;
struct Panic;
struct Stop(Reason);
/// Adds `n` after work off the loop, in the loop, and replies the new total.
struct Then(i64);
/// Replies `n` from a worker; with `None`, the worker panics.
struct Off(Option<i64>);
/// Calls `Get` on its own handle, from the handler or from a worker.
struct Reenter {
    from_worker: bool,
}

anvil_server::requests!(Probe, Call {
    Get => i64;
    Sleep => i64;
    Defer => i64;
    DropDeferred => i64;
    Panic => i64;
    Stop => i64;
    Then => i64;
    Off => i64;
    Reenter => Result<i64, CallError>, timeout = INFINITY;
});

struct Add(i64);
/// Answers the call `Defer` kept.
struct ReplyDeferred(i64);

anvil_server::casts!(Probe, Cast { Add, ReplyDeferred });

impl GenServer for Probe {
    type Args = (String, Log);
    type Call = Call;
    type Cast = Cast;
    type Info = i64;

    async fn init((name, log): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        if name.starts_with("fail") {
            return Err(format!("{name} cannot start"));
        }
        log.lock().unwrap().push(format!("init {name}"));
        if name == "calls back" {
            let (handle, log) = (me.handle(), log.clone());
            tokio::spawn(async move {
                let got = handle.send(Get).await;
                log.lock().unwrap().push(format!("called back: {got:?}"));
            });
            // The worker calls while this still starts.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(Probe {
            name,
            log,
            total: 0,
            kept: None,
        })
    }

    async fn handle_info(&mut self, msg: i64, _me: &Ctx<Self>) -> Flow {
        self.total *= msg;
        Flow::Continue
    }

    async fn terminate(&mut self, _reason: &Reason) {
        self.log
            .lock()
            .unwrap()
            .push(format!("terminate {}", self.name));
    }
}

impl HandleCall<Get> for Probe {
    async fn handle_call(&mut self, _: Get, _: &Ctx<Self>) -> Reply<Self, Get> {
        Reply::now(self.total)
    }
}

impl HandleCall<Sleep> for Probe {
    async fn handle_call(&mut self, Sleep(d): Sleep, _: &Ctx<Self>) -> Reply<Self, Sleep> {
        tokio::time::sleep(d).await;
        Reply::now(self.total)
    }
}

impl HandleCall<Defer> for Probe {
    async fn handle_call(&mut self, _: Defer, _: &Ctx<Self>) -> Reply<Self, Defer> {
        Reply::hold(|p: &mut Probe, from| p.kept = Some(from))
    }
}

impl HandleCall<DropDeferred> for Probe {
    async fn handle_call(&mut self, _: DropDeferred, _: &Ctx<Self>) -> Reply<Self, DropDeferred> {
        self.kept = None;
        Reply::now(0)
    }
}

impl HandleCall<Panic> for Probe {
    async fn handle_call(&mut self, _: Panic, _: &Ctx<Self>) -> Reply<Self, Panic> {
        panic!("{} was told to crash", self.name)
    }
}

impl HandleCall<Stop> for Probe {
    async fn handle_call(&mut self, Stop(r): Stop, _: &Ctx<Self>) -> Reply<Self, Stop> {
        Reply::stop(self.total, r)
    }
}

impl HandleCall<Then> for Probe {
    async fn handle_call(&mut self, Then(n): Then, _: &Ctx<Self>) -> Reply<Self, Then> {
        Reply::then(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            move |p: &mut Probe| {
                p.total += n;
                p.total
            }
        })
    }
}

impl HandleCall<Off> for Probe {
    async fn handle_call(&mut self, Off(n): Off, _: &Ctx<Self>) -> Reply<Self, Off> {
        Reply::off(async move { n.unwrap_or_else(|| panic!("the worker was told to crash")) })
    }
}

impl HandleCall<Reenter> for Probe {
    async fn handle_call(
        &mut self,
        Reenter { from_worker }: Reenter,
        me: &Ctx<Self>,
    ) -> Reply<Self, Reenter> {
        let me = me.handle();
        if from_worker {
            Reply::off(async move { me.send(Get).await })
        } else {
            Reply::now(me.send(Get).await)
        }
    }
}

impl HandleCast<Add> for Probe {
    async fn handle_cast(&mut self, Add(n): Add, _: &Ctx<Self>) -> Flow {
        self.total += n;
        Flow::Continue
    }
}

impl HandleCast<ReplyDeferred> for Probe {
    async fn handle_cast(&mut self, ReplyDeferred(n): ReplyDeferred, _: &Ctx<Self>) -> Flow {
        if let Some(f) = self.kept.take() {
            f.reply(n);
        }
        Flow::Continue
    }
}

fn log() -> Log {
    Arc::default()
}

fn probe(name: &str, h: &Handle<Probe>, log: &Log) -> ChildSpec {
    ChildSpec::worker(name, h, (name.to_owned(), log.clone()))
}

fn lines(log: &Log) -> Vec<String> {
    log.lock().unwrap().clone()
}

/// Waits (up to 5 s) until the log has `n` lines, then returns them.
async fn logged(log: &Log, n: usize) -> Vec<String> {
    for _ in 0..500 {
        if log.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    lines(log)
}

fn flags(strategy: Strategy, intensity: usize, period_ms: u64) -> Flags {
    Flags {
        strategy,
        intensity,
        period: Duration::from_millis(period_ms),
    }
}

async fn root(f: Flags, children: Vec<ChildSpec>) -> Root {
    Root::start(f, children).await.unwrap()
}

#[tokio::test]
async fn messages_are_handled_one_at_a_time_in_arrival_order() {
    let (h, l) = (Handle::new(), log());
    let _r = root(Flags::default(), vec![probe("a", &h, &l)]).await;
    for n in 1..=100 {
        h.cast(Add(n)).unwrap();
    }
    h.info(2).unwrap();
    h.cast(Add(1)).unwrap();
    // (5050 × 2) + 1: the info came between the casts, as sent.
    assert_eq!(h.send(Get).await, Ok(10101));
}

#[tokio::test]
async fn a_call_times_out_without_harming_the_server_and_a_missing_server_is_noproc() {
    let (h, l) = (Handle::new(), log());
    let _r = root(Flags::default(), vec![probe("a", &h, &l)]).await;
    let slow = h.send_timeout(Sleep(Duration::from_millis(300)), Duration::from_millis(50));
    assert_eq!(slow.await, Err(CallError::Timeout));
    assert_eq!(h.send(Get).await, Ok(0));
    assert_eq!(lines(&l), ["init a"]);

    let never: Handle<Probe> = Handle::new();
    assert_eq!(never.send(Get).await, Err(CallError::NoProc));
    assert_eq!(never.cast(Add(1)), Err(CallError::NoProc));
}

#[tokio::test]
async fn a_deferred_reply_reaches_the_caller_and_a_dropped_one_is_stopped() {
    let (h, l) = (Handle::new(), log());
    let _r = root(Flags::default(), vec![probe("a", &h, &l)]).await;
    let waiting = tokio::spawn({
        let h = h.clone();
        async move { h.send(Defer).await }
    });
    // The server keeps working while the caller waits.
    h.cast(Add(3)).unwrap();
    assert_eq!(h.send(Get).await, Ok(3));
    h.cast(ReplyDeferred(42)).unwrap();
    assert_eq!(waiting.await.unwrap(), Ok(42));

    let waiting = tokio::spawn({
        let h = h.clone();
        async move { h.send(Defer).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    h.send(DropDeferred).await.unwrap();
    assert_eq!(waiting.await.unwrap(), Err(CallError::Stopped));
}

#[tokio::test]
async fn a_panic_is_a_crash_the_supervisor_restarts_and_an_old_handle_still_works() {
    let (h, l) = (Handle::new(), log());
    let _r = root(
        flags(Strategy::OneForOne, 3, 5000),
        vec![probe("a", &h, &l)],
    )
    .await;
    h.cast(Add(7)).unwrap();
    assert_eq!(h.send(Get).await, Ok(7));
    assert_eq!(h.send(Panic).await, Err(CallError::Stopped));
    // Restarted from init: the state is new, and the handle made before the crash reaches it.
    assert_eq!(h.send(Get).await, Ok(0));
    assert_eq!(
        lines(&l),
        ["init a", "init a"],
        "no terminate after a panic"
    );
}

#[tokio::test]
async fn permanent_restarts_after_any_exit_transient_after_a_crash_temporary_never() {
    let (p, t, x, l) = (Handle::new(), Handle::new(), Handle::new(), log());
    let _r = root(
        flags(Strategy::OneForOne, 10, 5000),
        vec![
            probe("p", &p, &l),
            probe("t", &t, &l).restart(Restart::Transient),
            probe("x", &x, &l).restart(Restart::Temporary),
        ],
    )
    .await;
    for h in [&p, &t, &x] {
        assert_eq!(h.send(Stop(Reason::Normal)).await, Ok(0));
    }
    assert_eq!(
        p.send(Get).await,
        Ok(0),
        "permanent: back after a normal exit"
    );
    assert_eq!(t.send(Get).await, Err(CallError::NoProc));
    assert_eq!(x.send(Get).await, Err(CallError::NoProc));

    let (t2, l2) = (Handle::new(), log());
    let _r2 = root(
        flags(Strategy::OneForOne, 10, 5000),
        vec![probe("t", &t2, &l2).restart(Restart::Transient)],
    )
    .await;
    assert_eq!(t2.send(Panic).await, Err(CallError::Stopped));
    assert_eq!(t2.send(Get).await, Ok(0), "transient: back after a crash");
}

/// Starts a, b and c under `strategy`, crashes b, and returns the log once `n` lines are in.
async fn crash_b(strategy: Strategy, n: usize) -> Vec<String> {
    let (a, b, c, l) = (Handle::new(), Handle::new(), Handle::new(), log());
    let _r = root(
        flags(strategy, 3, 5000),
        vec![probe("a", &a, &l), probe("b", &b, &l), probe("c", &c, &l)],
    )
    .await;
    assert_eq!(b.send(Panic).await, Err(CallError::Stopped));
    let got = logged(&l, n).await;
    // Nothing more comes.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(lines(&l), got);
    got
}

#[tokio::test]
async fn each_strategy_restarts_exactly_its_children_in_order() {
    let start = ["init a", "init b", "init c"];
    assert_eq!(
        crash_b(Strategy::OneForOne, 4).await,
        [&start[..], &["init b"]].concat()
    );
    assert_eq!(
        crash_b(Strategy::OneForAll, 8).await,
        [
            &start[..],
            &["terminate c", "terminate a", "init a", "init b", "init c"]
        ]
        .concat()
    );
    assert_eq!(
        crash_b(Strategy::RestForOne, 6).await,
        [&start[..], &["terminate c", "init b", "init c"]].concat()
    );
}

#[tokio::test]
async fn too_many_restarts_escalate_to_the_parent_and_spaced_ones_do_not() {
    // Inner allows 1 restart in 5 s; its parent restarts it.
    let (w, v, inner, sibling, l) = (
        Handle::new(),
        Handle::new(),
        Handle::new(),
        Handle::new(),
        log(),
    );
    let r = root(
        flags(Strategy::OneForOne, 5, 5000),
        vec![
            ChildSpec::supervisor(
                "inner",
                &inner,
                Flags::default(),
                vec![probe("w", &w, &l), probe("v", &v, &l)],
            ),
            probe("s", &sibling, &l),
        ],
    )
    .await;
    assert_eq!(w.send(Panic).await, Err(CallError::Stopped));
    assert_eq!(w.send(Get).await, Ok(0), "first crash: restarted by inner");
    assert_eq!(w.send(Panic).await, Err(CallError::Stopped));
    assert_eq!(
        w.send(Get).await,
        Ok(0),
        "second crash: inner gave up, root restarted inner"
    );
    // Inner stopped v when it gave up; root's restart of inner started both again. The sibling was left alone.
    assert_eq!(
        logged(&l, 7).await,
        [
            "init w",
            "init v",
            "init s",
            "init w",
            "terminate v",
            "init w",
            "init v"
        ]
    );
    assert_eq!(*r.failed().borrow(), None);

    // Two crashes further apart than the period are each within intensity.
    let (w, l) = (Handle::new(), log());
    let r = root(flags(Strategy::OneForOne, 1, 200), vec![probe("w", &w, &l)]).await;
    for _ in 0..2 {
        assert_eq!(w.send(Panic).await, Err(CallError::Stopped));
        assert_eq!(w.send(Get).await, Ok(0));
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert_eq!(*r.failed().borrow(), None);
}

#[tokio::test]
async fn shutdown_stops_children_in_reverse_and_aborts_one_that_does_not_stop() {
    let (a, b, c, l) = (Handle::new(), Handle::new(), Handle::new(), log());
    let mut r = root(
        Flags::default(),
        vec![
            probe("a", &a, &l),
            probe("b", &b, &l).shutdown(Shutdown::Timeout(Duration::from_millis(100))),
            probe("c", &c, &l),
        ],
    )
    .await;
    // b is busy for a minute: it never sees the request to stop.
    let busy = tokio::spawn({
        let b = b.clone();
        async move {
            b.send_timeout(Sleep(Duration::from_secs(60)), Duration::from_secs(60))
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let t = tokio::time::Instant::now();
    r.shutdown().await;
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "b was aborted after 100 ms"
    );
    assert_eq!(
        lines(&l),
        ["init a", "init b", "init c", "terminate c", "terminate a"]
    );
    assert_eq!(busy.await.unwrap(), Err(CallError::Stopped));
    for h in [&a, &b, &c] {
        assert_eq!(h.send(Get).await, Err(CallError::NoProc));
    }
}

#[tokio::test]
async fn children_start_and_stop_at_runtime_and_a_finished_transient_one_is_removed() {
    let (sup, l) = (Handle::<Supervisor>::new(), log());
    let _r = root(
        Flags::default(),
        vec![ChildSpec::supervisor(
            "sessions",
            &sup,
            flags(Strategy::OneForOne, 3, 5000),
            vec![],
        )],
    )
    .await;
    let (one, two) = (Handle::new(), Handle::new());
    sup.start_child(probe("one", &one, &l)).await.unwrap();
    sup.start_child(probe("two", &two, &l).restart(Restart::Transient))
        .await
        .unwrap();
    assert!(
        sup.start_child(probe("one", &one, &l)).await.is_err(),
        "ids are unique"
    );
    assert_eq!(one.send(Get).await, Ok(0));
    assert_eq!(sup.which_children().await.unwrap(), ["one", "two"]);

    sup.terminate_child("one").await.unwrap();
    assert_eq!(one.send(Get).await, Err(CallError::NoProc));
    assert_eq!(two.send(Stop(Reason::Normal)).await, Ok(0));
    assert_eq!(two.send(Get).await, Err(CallError::NoProc));
    assert_eq!(sup.which_children().await.unwrap(), Vec::<String>::new());
    assert_eq!(
        lines(&l),
        ["init one", "init two", "terminate one", "terminate two"]
    );
}

#[tokio::test]
async fn a_root_that_gives_up_reports_failed_and_its_servers_are_gone() {
    let (w, l) = (Handle::new(), log());
    let r = root(Flags::default(), vec![probe("w", &w, &l)]).await;
    assert_eq!(w.send(Panic).await, Err(CallError::Stopped));
    assert_eq!(w.send(Get).await, Ok(0));
    assert_eq!(w.send(Panic).await, Err(CallError::Stopped));
    let mut failed = r.failed();
    let reason = tokio::time::timeout(Duration::from_secs(5), failed.wait_for(Option::is_some))
        .await
        .unwrap()
        .unwrap()
        .clone()
        .unwrap();
    assert!(
        reason.contains("max restart intensity") && reason.contains("after w"),
        "{reason}"
    );
    assert_eq!(w.send(Get).await, Err(CallError::NoProc));
    assert_eq!(
        r.sup.which_children().await,
        Err(CallError::NoProc.to_string())
    );
}

#[tokio::test]
async fn a_child_that_fails_its_first_start_is_noproc_at_once() {
    let fast = Duration::from_secs(1);
    // At runtime.
    let (sup, l) = (Handle::<Supervisor>::new(), log());
    let _r = root(
        Flags::default(),
        vec![ChildSpec::supervisor(
            "sessions",
            &sup,
            Flags::default(),
            vec![],
        )],
    )
    .await;
    let bad = Handle::new();
    let e = sup
        .start_child(probe("fail-a", &bad, &l))
        .await
        .unwrap_err();
    assert!(e.contains("fail-a cannot start"), "{e}");
    assert_eq!(bad.send_timeout(Get, fast).await, Err(CallError::NoProc));
    assert_eq!(sup.which_children().await.unwrap(), Vec::<String>::new());

    // In a supervisor's init: the tree does not start, the one started before it is stopped, and both handles say so.
    let (ok, bad, l) = (Handle::new(), Handle::new(), log());
    let e = Root::start(
        Flags::default(),
        vec![probe("a", &ok, &l), probe("fail-b", &bad, &l)],
    )
    .await
    .err()
    .unwrap();
    assert!(e.contains("fail-b failed to start"), "{e}");
    assert_eq!(lines(&l), ["init a", "terminate a"]);
    assert_eq!(ok.send_timeout(Get, fast).await, Err(CallError::NoProc));
    assert_eq!(bad.send_timeout(Get, fast).await, Err(CallError::NoProc));
}

/// Monitors one server and logs each `Down` it gets.
struct Watcher {
    log: Log,
}

anvil_server::requests!(Watcher, WatcherCall {});
anvil_server::casts!(Watcher, WatcherCast {});

impl GenServer for Watcher {
    type Args = (Handle<Probe>, Log);
    type Call = WatcherCall;
    type Cast = WatcherCast;
    type Info = Reason;

    async fn init((watched, log): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        me.monitor_server(&watched, |reason| reason);
        Ok(Watcher { log })
    }

    async fn handle_info(&mut self, reason: Reason, _: &Ctx<Self>) -> Flow {
        self.log.lock().unwrap().push(format!("down {reason}"));
        Flow::Continue
    }
}

#[tokio::test]
async fn a_monitor_tells_why_its_server_ended_once_and_noproc_when_none_runs() {
    let (h, l, seen) = (Handle::new(), log(), log());
    let w = Handle::<Watcher>::new();
    let r = root(
        flags(Strategy::OneForOne, 5, 5_000),
        vec![
            probe("a", &h, &l),
            ChildSpec::worker("w", &w, (h.clone(), seen.clone())),
        ],
    )
    .await;
    assert_eq!(h.send(Panic).await, Err(CallError::Stopped));
    assert_eq!(
        logged(&seen, 1).await,
        ["down panicked: a was told to crash"]
    );
    // The monitor was for the run that crashed: the restarted one's end is not reported.
    assert_eq!(h.send(Get).await, Ok(0));
    assert_eq!(h.send(Panic).await, Err(CallError::Stopped));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(lines(&seen).len(), 1);

    let (never, quiet) = (Handle::<Probe>::new(), log());
    let w2 = Handle::<Watcher>::new();
    r.sup
        .start_child(ChildSpec::worker("w2", &w2, (never, quiet.clone())))
        .await
        .unwrap();
    assert_eq!(logged(&quiet, 1).await, ["down noproc"]);
}

#[tokio::test]
async fn a_monitor_sees_a_shutdown_as_a_shutdown() {
    let (h, l, seen) = (Handle::new(), log(), log());
    let w = Handle::<Watcher>::new();
    let r = root(
        Flags::default(),
        vec![
            probe("a", &h, &l),
            ChildSpec::worker("w", &w, (h.clone(), seen.clone())),
        ],
    )
    .await;
    r.sup.terminate_child("a").await.unwrap();
    assert_eq!(logged(&seen, 1).await, ["down shutdown"]);
}

#[tokio::test]
async fn then_applies_its_step_in_the_loop_and_replies_off_replies_from_a_worker() {
    let (h, l) = (Handle::new(), log());
    let _r = root(Flags::default(), vec![probe("a", &h, &l)]).await;
    // The server keeps handling while the work runs.
    let then = tokio::spawn({
        let h = h.clone();
        async move { h.send(Then(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(h.send(Get).await, Ok(0));
    assert_eq!(then.await.unwrap(), Ok(5));
    assert_eq!(h.send(Get).await, Ok(5));

    assert_eq!(h.send(Off(Some(9))).await, Ok(9));
    // A worker that panics drops the reply; the server is unharmed.
    assert_eq!(h.send(Off(None)).await, Err(CallError::Stopped));
    assert_eq!(h.send(Get).await, Ok(5));
}

/// Work a server's `init` spawns may call it before `init` is over, at its very first start too: the call waits for it.
/// The work queue starts a goal's group so when Anvil starts.
#[tokio::test]
async fn a_call_while_the_server_first_starts_waits_for_it() {
    let (h, l) = (Handle::new(), log());
    let _r = root(Flags::default(), vec![probe("calls back", &h, &l)]).await;
    assert_eq!(
        logged(&l, 2).await,
        ["init calls back", "called back: Ok(0)"]
    );
}

#[tokio::test]
async fn a_server_calling_itself_fails_at_once_and_a_worker_may_call_it() {
    let (h, l) = (Handle::new(), log());
    let _r = root(Flags::default(), vec![probe("a", &h, &l)]).await;
    h.cast(Add(4)).unwrap();
    // Even with no timeout: the server's own task would be the one to answer.
    let Ok(own) = tokio::time::timeout(
        Duration::from_secs(2),
        h.send(Reenter { from_worker: false }),
    )
    .await
    else {
        panic!("a self-call returns at once instead of hanging");
    };
    assert_eq!(own, Ok(Err(CallError::Deadlock)));
    // A worker is another task: its call queues like anyone's.
    assert_eq!(h.send(Reenter { from_worker: true }).await, Ok(Ok(4)));
    assert_eq!(h.send(Get).await, Ok(4));
}

/// A cast is named by its message (a call by the same macro pattern), for the log of a handler that holds up its
/// mailbox.
#[test]
fn a_cast_is_named_by_its_message() {
    use anvil_server::otp::Casts;
    assert_eq!(Casts::<Probe>::name(&Cast::from(Add(1))), "Add");
    assert_eq!(
        Casts::<Probe>::name(&Cast::from(ReplyDeferred(1))),
        "ReplyDeferred"
    );
}

/// The server's Rust sources (by path from `src`) that say one of `words`.
fn sources_naming(words: &[&str]) -> Vec<String> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut dirs, mut found) = (vec![src.clone()], vec![]);
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                if words.iter().any(|w| text.contains(w)) {
                    let name = path.strip_prefix(&src).unwrap();
                    found.push(name.to_string_lossy().into_owned());
                }
            }
        }
    }
    found.sort();
    found
}

/// `spans` is the goals server's state (`docs/decisions.md`, Spans): nothing outside its module reads or writes it.
#[test]
fn spans_are_touched_only_by_the_goals_server() {
    let named = sources_naming(&["FROM spans", "INTO spans", "UPDATE spans", "JOIN spans"]);
    assert!(
        named.contains(&"local/goals/spans.rs".to_owned()),
        "{named:?}"
    );
    let outside: Vec<_> = named
        .iter()
        .filter(|f| !f.starts_with("local/goals"))
        .collect();
    assert!(outside.is_empty(), "{outside:?}");
}

/// The goals server's tables, as SQL names them (`goal_groups`, `goal_steps` and the rest start with `goal_`).
const GOAL_TABLES: [&str; 8] = [
    "FROM goals",
    "JOIN goals",
    "FROM goal_",
    "JOIN goal_",
    "INTO goal",
    "UPDATE goal",
    "FROM review_sessions",
    "JOIN review_sessions",
];

/// An MCP tool asks the goals server (invariant 8); it never queries its tables.
#[test]
fn mcp_tools_read_no_goal_table() {
    let named = sources_naming(&GOAL_TABLES);
    assert!(named.contains(&"local/goals.rs".to_owned()), "{named:?}");
    assert!(!named.contains(&"local/mcp.rs".to_owned()), "{named:?}");
}

/// The terminals' list asks the goals server for each session's goal (`docs/decisions.md`, OTP actors).
#[test]
fn terminals_read_no_goal_table() {
    let named = sources_naming(&GOAL_TABLES);
    assert!(
        !named.contains(&"local/terminals.rs".to_owned()),
        "{named:?}"
    );
}
