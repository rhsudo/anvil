//! The model queue's policy (G8, new): at most `limit` model calls run at once (0 means 1). A free slot goes to the
//! oldest interactive waiter (a chat, Run review, Generate guide), then the oldest background one (pictures,
//! briefings). Nothing running is ever stopped. Pure: the server's `Agent` wraps it with the waiting itself.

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

#[derive(Debug)]
pub struct Line {
    limit: u32,
    running: Vec<(u64, String)>,
    interactive: VecDeque<(u64, String)>,
    background: VecDeque<(u64, String)>,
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

    /// Joins the line; true when the call may start now.
    pub fn join(&mut self, id: u64, priority: Priority, label: &str) -> bool {
        let entry = (id, label.to_string());
        if self.waiters() == 0 && (self.running.len() as u32) < self.limit {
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
        self.interactive.retain(|(i, _)| *i != id);
        self.background.retain(|(i, _)| *i != id);
        self.running.retain(|(i, _)| *i != id);
        self.admit()
    }

    /// A new limit (0 means 1): waiters start at once when it grows; running calls finish when it shrinks.
    pub fn set_limit(&mut self, limit: u32) -> Vec<u64> {
        self.limit = limit.max(1);
        self.admit()
    }

    /// How many waiters run before `id`.
    pub fn ahead(&self, id: u64) -> usize {
        self.order().position(|(i, _)| *i == id).unwrap_or(0)
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            limit: self.limit,
            running: self.running.iter().map(|(_, l)| l.clone()).collect(),
            waiting: self.order().map(|(_, l)| l.clone()).collect(),
        }
    }

    fn waiters(&self) -> usize {
        self.interactive.len() + self.background.len()
    }

    fn order(&self) -> impl Iterator<Item = &(u64, String)> {
        self.interactive.iter().chain(self.background.iter())
    }

    fn admit(&mut self) -> Vec<u64> {
        let mut started = vec![];
        while (self.running.len() as u32) < self.limit {
            let Some(next) = self
                .interactive
                .pop_front()
                .or_else(|| self.background.pop_front())
            else {
                break;
            };
            started.push(next.0);
            self.running.push(next);
        }
        started
    }
}
