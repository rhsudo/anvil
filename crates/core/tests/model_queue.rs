//! The model queue (G8, new: no donor module). At most `limit` model calls run at once; a free slot goes to the oldest
//! interactive waiter, then the oldest background one.

use anvil_core::model_queue::{Line, Priority::*};

#[test]
fn one_call_at_a_time_by_default_and_a_release_admits_the_next() {
    let mut q = Line::new(0);
    assert_eq!(q.limit(), 1, "0 means 1");
    assert!(q.join(1, Background, "pictures"));
    assert!(!q.join(2, Background, "pictures"));
    assert!(!q.join(3, Background, "briefing"));
    assert_eq!(q.release(1), vec![2]);
    assert_eq!(q.release(2), vec![3]);
    assert_eq!(q.release(3), Vec::<u64>::new());
    assert_eq!(q.snapshot().running.len(), 0);
}

#[test]
fn interactive_work_goes_ahead_of_background_work_without_interrupting_it() {
    let mut q = Line::new(1);
    assert!(q.join(1, Background, "pictures"));
    assert!(!q.join(2, Background, "pictures"));
    assert!(!q.join(3, Interactive, "chat"));
    assert!(!q.join(4, Interactive, "review"));
    // Nothing running is stopped; the chat takes the next slot, then the review, then the pictures.
    assert_eq!(q.ahead(3), 0);
    assert_eq!(q.ahead(2), 2);
    assert_eq!(q.release(1), vec![3]);
    assert_eq!(q.release(3), vec![4]);
    assert_eq!(q.release(4), vec![2]);
}

#[test]
fn a_raised_limit_admits_waiters_at_once_and_a_lowered_one_never_stops_running_calls() {
    let mut q = Line::new(1);
    q.join(1, Background, "a");
    q.join(2, Background, "b");
    q.join(3, Background, "c");
    assert_eq!(q.set_limit(3), vec![2, 3]);
    assert_eq!(q.set_limit(1), Vec::<u64>::new());
    assert_eq!(q.snapshot().running.len(), 3, "running calls finish");
    q.join(4, Interactive, "chat");
    assert_eq!(
        q.release(1),
        Vec::<u64>::new(),
        "still two running, over the new limit"
    );
    assert_eq!(q.release(2), Vec::<u64>::new());
    assert_eq!(q.release(3), vec![4]);
}

#[test]
fn a_waiter_that_gives_up_leaves_the_line() {
    let mut q = Line::new(1);
    q.join(1, Background, "a");
    q.join(2, Background, "b");
    q.join(3, Background, "c");
    q.release(2); // gave up while waiting: not running, so nothing is admitted
    assert_eq!(q.snapshot().waiting, vec!["c".to_string()]);
    assert_eq!(q.release(1), vec![3]);
}

#[test]
fn the_snapshot_names_what_runs_and_what_waits_in_order() {
    let mut q = Line::new(1);
    q.join(1, Background, "pictures for #12");
    q.join(2, Background, "briefing");
    q.join(3, Interactive, "chat");
    let s = q.snapshot();
    assert_eq!(s.running, vec!["pictures for #12".to_string()]);
    assert_eq!(s.waiting, vec!["chat".to_string(), "briefing".to_string()]);
    assert_eq!(s.limit, 1);
}
