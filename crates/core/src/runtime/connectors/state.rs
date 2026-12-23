//! What a trigger node keeps on the disk: `<userDir>/connectors-state/<node id>.json`.
//!
//! One file holds the cursor and the events that the flow did not take yet, so one atomic write
//! changes the two together: an event is never lost between the service and the flow.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The ids that a webhook remembers, the oldest one goes first.
const MAX_SEEN: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Event {
    pub id: String,
    pub topic: String,
    pub payload: Value,
}

/// A webhook that the runtime made in the service.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Hook {
    /// The id of the trigger, and the values of its fields at that time.
    pub trigger: String,
    pub values: Map<String, Value>,
    pub url: String,
    /// The hash of the request that made it.
    pub hash: String,
}

/// The part that belongs to one source: another trigger, Account or field starts a new one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Progress {
    pub source: String,
    /// The first run is done.
    pub started: bool,
    pub cursor: Value,
    pub seen: VecDeque<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    pub progress: Progress,
    pub pending: VecDeque<Event>,
    pub hook: Option<Hook>,
    #[serde(skip)]
    path: PathBuf,
    /// The memory is newer than the file.
    #[serde(skip)]
    pub dirty: bool,
    #[serde(skip)]
    written: Option<Instant>,
    /// The node stopped: a late request must not change the file of the next node.
    #[serde(skip)]
    pub closed: bool,
}

impl State {
    /// Read the file. The text is the reason why a file that exists is not used.
    pub fn load(path: PathBuf) -> (Self, Option<String>) {
        let read = match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice::<State>(&text).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(e.to_string()),
        };
        let (state, problem) = match read {
            Ok(state) => (state, None),
            Err(e) => (State::default(), Some(format!("cannot read {}: {e}. This is a first start", path.display()))),
        };
        (State { path, ..state }, problem)
    }

    // shortcut: each write has the whole file, use an append-only log for a service with more than
    // some tens of events per second.
    pub async fn save(&mut self) -> crate::Result<()> {
        let (path, text) = (self.path.clone(), serde_json::to_vec(self)?);
        tokio::task::spawn_blocking(move || crate::utils::write_file_atomic(&path, &text))
            .await?
            .map_err(|e| super::error(format!("cannot write {}: {e}", self.path.display())))?;
        self.dirty = false;
        self.written = Some(Instant::now());
        Ok(())
    }

    /// Whether the last write is more than one second old: the removal of an event can wait. After
    /// a crash, the flow then gets the events of this second again.
    pub fn is_old(&self) -> bool {
        self.written.is_none_or(|t| t.elapsed().as_secs() >= 1)
    }

    pub fn remember(&mut self, id: String) {
        self.progress.seen.push_back(id);
        while self.progress.seen.len() > MAX_SEEN {
            self.progress.seen.pop_front();
        }
    }

    pub fn delete_file(&self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            crate::runtime::red_log::error(format!("cannot delete {}: {e}", self.path.display()));
        }
    }
}
