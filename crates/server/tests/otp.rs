//! The OTP module (`.ai/otp-actors/spec.md`, tests 1–10) on a small test server.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anvil_server::otp::{
    CallError, ChildSpec, Ctx, Flags, Flow, GenServer, Handle, Reason, ReplyTo, Restart, Root,
    Shutdown, Strategy, Supervisor,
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

anvil_server::requests!(Probe, Call {
    Get => i64;
    Sleep => i64;
    Defer => i64;
    DropDeferred => i64;
    Panic => i64;
    Stop => i64;
});

enum Cast {
    Add(i64),
    ReplyDeferred(i64),
}

impl GenServer for Probe {
    type Args = (String, Log);
    type Call = Call;
    type Cast = Cast;
    type Info = i64;

    async fn init((name, log): Self::Args, _me: &Ctx<Self>) -> Result<Self, String> {
        if name.starts_with("fail") {
            return Err(format!("{name} cannot start"));
        }
        log.lock().unwrap().push(format!("init {name}"));
        Ok(Probe {
            name,
            log,
            total: 0,
            kept: None,
        })
    }

    async fn handle_call(&mut self, msg: Call, _me: &Ctx<Self>) -> Flow {
        match msg {
            Call::Get(Get, from) => from.reply(self.total),
            Call::Sleep(Sleep(d), from) => {
                tokio::time::sleep(d).await;
                from.reply(self.total)
            }
            Call::Defer(Defer, from) => self.kept = Some(from),
            Call::DropDeferred(DropDeferred, from) => {
                self.kept = None;
                from.reply(0)
            }
            Call::Panic(Panic, _) => panic!("{} was told to crash", self.name),
            Call::Stop(Stop(r), from) => {
                from.reply(self.total);
                return Flow::Stop(r);
            }
        }
        Flow::Continue
    }

    async fn handle_cast(&mut self, msg: Cast, _me: &Ctx<Self>) -> Flow {
        match msg {
            Cast::Add(n) => self.total += n,
            Cast::ReplyDeferred(n) => {
                if let Some(f) = self.kept.take() {
                    f.reply(n);
                }
            }
        }
        Flow::Continue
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
        h.cast(Cast::Add(n)).unwrap();
    }
    h.info(2).unwrap();
    h.cast(Cast::Add(1)).unwrap();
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
    assert_eq!(never.cast(Cast::Add(1)), Err(CallError::NoProc));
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
    h.cast(Cast::Add(3)).unwrap();
    assert_eq!(h.send(Get).await, Ok(3));
    h.cast(Cast::ReplyDeferred(42)).unwrap();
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
    h.cast(Cast::Add(7)).unwrap();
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

enum NoCalls {}

impl GenServer for Watcher {
    type Args = (Handle<Probe>, Log);
    type Call = NoCalls;
    type Cast = ();
    type Info = Reason;

    async fn init((watched, log): Self::Args, me: &Ctx<Self>) -> Result<Self, String> {
        me.monitor_server(&watched, |reason| reason);
        Ok(Watcher { log })
    }

    async fn handle_call(&mut self, msg: NoCalls, _: &Ctx<Self>) -> Flow {
        match msg {}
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
