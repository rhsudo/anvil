//! Anvil's feature flags: which code is wired in (docs/adding-a-group.md). The settings actor keeps the reader's
//! switches and pushes them; a request, a run or a round clones the pushed `Flags` once and passes it along.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::proto::anvil::v1::{Flag as Wire, FlagState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Flag {
    Github,
}

impl Flag {
    pub const ALL: [Flag; 1] = [Flag::Github];

    /// Its id: stored, shown and written in the ledger.
    pub fn as_str(self) -> &'static str {
        match self {
            Flag::Github => "github",
        }
    }

    pub fn parse(s: &str) -> Option<Flag> {
        Flag::ALL.into_iter().find(|f| f.as_str() == s)
    }

    pub fn about(self) -> &'static str {
        match self {
            Flag::Github => "GitHub in Settings › Adapters. It can't be set up yet.",
        }
    }

    /// Until the reader switches it. Off for a flag that hides unfinished work.
    pub fn default_on(self) -> bool {
        match self {
            Flag::Github => false,
        }
    }

    pub(crate) fn wire(self) -> Wire {
        match self {
            Flag::Github => Wire::FLAG_GITHUB,
        }
    }

    pub(crate) fn from_wire(w: Wire) -> Option<Flag> {
        Flag::ALL.into_iter().find(|f| f.wire() == w)
    }
}

/// Every flag's value at one moment: the reader's switches over the defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags(BTreeMap<Flag, bool>);

impl Flags {
    pub fn on(&self, flag: Flag) -> bool {
        self.switched(flag).unwrap_or(flag.default_on())
    }

    /// The reader's switch; `None` when they never touched it.
    pub fn switched(&self, flag: Flag) -> Option<bool> {
        self.0.get(&flag).copied()
    }

    pub(crate) fn with(mut self, flag: Flag, on: bool) -> Self {
        self.0.insert(flag, on);
        self
    }

    /// The stored switches (`{"github": true}`). An id Anvil no longer knows is left out.
    pub(crate) fn parse(stored: &str) -> Self {
        let saved: serde_json::Map<String, Value> =
            serde_json::from_str(stored).unwrap_or_default();
        Self(
            saved
                .iter()
                .filter_map(|(id, on)| Some((Flag::parse(id)?, on.as_bool()?)))
                .collect(),
        )
    }

    pub(crate) fn stored(&self) -> String {
        let saved: serde_json::Map<String, Value> = self
            .0
            .iter()
            .map(|(f, on)| (f.as_str().to_owned(), Value::Bool(*on)))
            .collect();
        Value::Object(saved).to_string()
    }

    pub(crate) fn wire(&self) -> Vec<FlagState> {
        Flag::ALL
            .into_iter()
            .map(|f| FlagState {
                flag: f.wire().into(),
                id: f.as_str().into(),
                about: f.about().into(),
                default_on: f.default_on(),
                on: self.on(f),
                switched: self.switched(f).is_some(),
                ..Default::default()
            })
            .collect()
    }
}
