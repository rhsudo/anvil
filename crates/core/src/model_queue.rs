//! The model queue's policy (G8, new): at most `limit` calls to each model run at once (0 means 1); different models
//! run side by side. A model's free slot goes to its oldest interactive waiter (a chat, Run review, Generate guide),
//! then its oldest background one (pictures, briefings). Nothing running is ever stopped. Pure: the server's `Agent`
//! wraps it with the waiting itself.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Interactive,
    Background,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub limit: u32,
    /// What runs, oldest first.
    pub running: Vec<String>,
    /// What waits, in the order it will run.
    pub waiting: Vec<String>,
}

/// A call in the line: its id, the model it calls, and how the queue names it.
type Entry = (u64, String, String);

#[derive(Debug)]
pub struct Line {
    limit: u32,
    running: Vec<Entry>,
    interactive: VecDeque<Entry>,
    background: VecDeque<Entry>,
}

impl Line {
    pub fn new(limit: u32) -> Line {
        Line {
            limit: limit.max(1),
            running: vec![],
            interactive: VecDeque::new(),
            background: VecDeque::new(),
        }
    }

    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// Joins the line for `model`; true when the call may start now.
    pub fn join(&mut self, id: u64, priority: Priority, model: &str, label: &str) -> bool {
        let entry = (id, model.to_string(), label.to_string());
        if !self.order().any(|e| e.1 == model) && self.free(model) {
            self.running.push(entry);
            return true;
        }
        match priority {
            Priority::Interactive => self.interactive.push_back(entry),
            Priority::Background => self.background.push_back(entry),
        }
        false
    }

    /// Ends a call, or a wait given up: the ids that may start now.
    pub fn release(&mut self, id: u64) -> Vec<u64> {
        self.interactive.retain(|e| e.0 != id);
        self.background.retain(|e| e.0 != id);
        self.running.retain(|e| e.0 != id);
        self.admit()
    }

    /// A new limit (0 means 1): waiters start at once when it grows; running calls finish when it shrinks.
    pub fn set_limit(&mut self, limit: u32) -> Vec<u64> {
        self.limit = limit.max(1);
        self.admit()
    }

    /// How many waiters for the same model run before `id`.
    pub fn ahead(&self, id: u64) -> usize {
        let Some(model) = self.order().find(|e| e.0 == id).map(|e| &e.1) else {
            return 0;
        };
        self.order()
            .take_while(|e| e.0 != id)
            .filter(|e| &e.1 == model)
            .count()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            limit: self.limit,
            running: self.running.iter().map(|e| e.2.clone()).collect(),
            waiting: self.order().map(|e| e.2.clone()).collect(),
        }
    }

    fn free(&self, model: &str) -> bool {
        (self.running.iter().filter(|e| e.1 == model).count() as u32) < self.limit
    }

    fn order(&self) -> impl Iterator<Item = &Entry> {
        self.interactive.iter().chain(self.background.iter())
    }

    /// Starts every waiter whose model has a free slot, interactive first, each line oldest first.
    fn admit(&mut self) -> Vec<u64> {
        let mut started = vec![];
        for interactive in [true, false] {
            let mut i = 0;
            loop {
                let line = if interactive {
                    &self.interactive
                } else {
                    &self.background
                };
                let Some(e) = line.get(i) else { break };
                if self.free(&e.1) {
                    let line = if interactive {
                        &mut self.interactive
                    } else {
                        &mut self.background
                    };
                    let e = line.remove(i).expect("present");
                    started.push(e.0);
                    self.running.push(e);
                } else {
                    i += 1;
                }
            }
        }
        started
    }
}
