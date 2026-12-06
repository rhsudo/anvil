//! The model queue (G8): every model call takes a permit for its model first, so at most `limit` calls to each model
//! run at once (Settings › Calls at once per model, default 1); different models run side by side. The policy is
//! `anvil_core::ai::model_queue::Line`; this adds the waiting. A permit is released when dropped, also when its waiter
//! gives up (a cancelled run), so the line never stalls.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anvil_core::ai::model_queue::{Line, Priority, QueueCall, Snapshot};
use tokio::sync::{oneshot, watch};

pub struct Gate {
    inner: Mutex<Inner>,
    snapshot: watch::Sender<Snapshot<QueueCall>>,
}

struct Inner {
    line: Line<QueueCall>,
    next: u64,
    waiters: HashMap<u64, oneshot::Sender<()>>,
}

/// A held slot; dropping it frees the slot for the next waiter.
pub struct Permit {
    gate: Arc<Gate>,
    id: u64,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.gate.release(self.id);
    }
}

impl std::fmt::Debug for Permit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Permit({})", self.id)
    }
}

impl Gate {
    pub fn new(limit: u32) -> Arc<Gate> {
        let line = Line::new(limit);
        Arc::new(Gate {
            snapshot: watch::Sender::new(line.snapshot()),
            inner: Mutex::new(Inner {
                line,
                next: 0,
                waiters: HashMap::new(),
            }),
        })
    }

    /// Waits for a slot on `model`. `on_wait` hears how many run before this call when it has to wait (not called
    /// otherwise).
    pub async fn acquire(
        self: &Arc<Self>,
        priority: Priority,
        model: &str,
        call: QueueCall,
        on_wait: impl FnOnce(usize),
    ) -> Permit {
        let (rx, ahead) = {
            let mut i = self.inner.lock().expect("gate");
            let id = i.next;
            i.next += 1;
            let now = i.line.join(id, priority, model, call);
            let permit = Permit {
                gate: self.clone(),
                id,
            };
            if now {
                drop(i);
                self.publish();
                return permit;
            }
            let (tx, rx) = oneshot::channel();
            i.waiters.insert(id, tx);
            let ahead = i.line.ahead(id);
            ((rx, permit), ahead)
        };
        self.publish();
        on_wait(ahead);
        // The permit exists while waiting: a dropped waiter releases its place in the line.
        let (rx, permit) = rx;
        let _ = rx.await;
        permit
    }

    pub fn set_limit(&self, limit: u32) {
        let started = self.inner.lock().expect("gate").line.set_limit(limit);
        self.wake(started);
    }

    pub fn limit(&self) -> u32 {
        self.inner.lock().expect("gate").line.limit()
    }

    /// What runs and what waits, now and on each change.
    pub fn watch(&self) -> watch::Receiver<Snapshot<QueueCall>> {
        self.snapshot.subscribe()
    }

    fn release(&self, id: u64) {
        let started = {
            let mut i = self.inner.lock().expect("gate");
            i.waiters.remove(&id);
            i.line.release(id)
        };
        self.wake(started);
    }

    /// Tells the admitted waiters to go; one that already gave up is released again, so its slot passes on.
    fn wake(&self, mut started: Vec<u64>) {
        while let Some(id) = started.pop() {
            let tx = self.inner.lock().expect("gate").waiters.remove(&id);
            if let Some(tx) = tx
                && tx.send(()).is_err()
            {
                started.extend(self.inner.lock().expect("gate").line.release(id));
            }
        }
        self.publish();
    }

    fn publish(&self) {
        let s = self.inner.lock().expect("gate").line.snapshot();
        self.snapshot.send_replace(s);
    }
}
