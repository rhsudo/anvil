//! Ported from the donor's `lib/queue-signal-store.ts`: the per-account status cache. Event dispatch and render
//! stamps are renderer concerns and are not ported; the server publishes a new snapshot instead.

use std::collections::HashMap;

use crate::queue::signals::{
    QUEUE_SIGNALS_TTL, QueueSignalRequest, QueueSignals, queue_signal_key,
};

#[derive(Clone, Debug)]
pub struct SignalEntry {
    pub value: QueueSignals,
    pub expires: i64,
}

/// PR status keyed by PR URL and head SHA.
#[derive(Clone, Debug, Default)]
pub struct SignalCache {
    pub entries: HashMap<String, SignalEntry>,
}

impl SignalCache {
    /// Store status values. A value never replaces a newer one for the same PR revision.
    pub fn publish(&mut self, values: impl IntoIterator<Item = QueueSignals>) {
        for value in values {
            let key = queue_signal_key(&value.url, &value.head_sha);
            if self
                .entries
                .get(&key)
                .is_some_and(|e| e.value.checked_at > value.checked_at)
            {
                continue;
            }
            let expires = value.checked_at + QUEUE_SIGNALS_TTL;
            self.entries.insert(key, SignalEntry { value, expires });
        }
    }

    pub fn value(&self, request: &QueueSignalRequest) -> Option<&QueueSignals> {
        self.entries
            .get(&queue_signal_key(&request.url, &request.head_sha))
            .map(|e| &e.value)
    }

    /// The stored values for these PR revisions, in request order. Missing revisions are skipped.
    pub fn values(&self, requests: &[QueueSignalRequest]) -> Vec<&QueueSignals> {
        requests.iter().filter_map(|r| self.value(r)).collect()
    }
}
