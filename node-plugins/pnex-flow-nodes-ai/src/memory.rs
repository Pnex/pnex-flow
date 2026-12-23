//! The memory of an agent: the last turns of each session, in the context of the node. It has only the
//! text of the turns: a provider does not accept old tool calls and thinking in a shorter history.

use pnex_flow_core::Result;
use pnex_flow_core::runtime::context::Context;
use pnex_flow_core::runtime::model::Variant;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const KEY: &str = "aiMemory";
const MAX_SESSIONS: usize = 100;
/// The most text in one memory. The default context store has 16 MB for all the nodes.
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Serialize, Deserialize, Clone)]
struct Turn {
    user: String,
    assistant: String,
}

#[derive(Serialize, Deserialize)]
struct Session {
    key: String,
    turns: Vec<Turn>,
}

/// All the sessions. The last one is the most recent one.
#[derive(Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct Memory(Vec<Session>);

impl Memory {
    pub async fn load(context: &Context) -> Result<Self> {
        Ok(match context.get_value(KEY, None, &[]).await? {
            Some(value) => serde_json::from_value(serde_json::to_value(value)?)?,
            None => Self::default(),
        })
    }

    pub async fn save(&self, context: &Context) -> Result<()> {
        context.set_value(KEY, Some(Variant::from(serde_json::to_value(self)?)), None, &[]).await
    }

    pub fn messages(&self, key: &str) -> Vec<Value> {
        let turns = self.0.iter().filter(|session| session.key == key).flat_map(|session| &session.turns);
        turns
            .flat_map(|turn| {
                [json!({"role": "user", "content": turn.user}), json!({"role": "assistant", "content": turn.assistant})]
            })
            .collect()
    }

    pub fn add(&mut self, key: &str, user: String, assistant: String, max_turns: usize) {
        let mut turns = match self.0.iter().position(|session| session.key == key) {
            Some(index) => self.0.remove(index).turns,
            None => Vec::new(),
        };
        turns.push(Turn { user, assistant });
        turns.drain(..turns.len().saturating_sub(max_turns));
        self.0.push(Session { key: key.to_owned(), turns });
        self.0.drain(..self.0.len().saturating_sub(MAX_SESSIONS));
        // The oldest session goes first, then the oldest turns of the last session.
        while self.bytes() > MAX_BYTES {
            if self.0.len() > 1 {
                self.0.remove(0);
            } else if !self.0[0].turns.is_empty() {
                self.0[0].turns.remove(0);
            } else {
                self.0.clear();
            }
        }
    }

    fn bytes(&self) -> usize {
        let turns = |session: &Session| session.turns.iter().map(|t| t.user.len() + t.assistant.len()).sum::<usize>();
        self.0.iter().map(|session| session.key.len() + turns(session)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_has_limits() {
        let mut memory = Memory::default();
        for n in 0..5 {
            memory.add("a", format!("q{n}"), format!("r{n}"), 2);
        }
        assert_eq!(memory.messages("a").len(), 4);
        assert_eq!(memory.messages("a")[0]["content"], "q3");
        assert!(memory.messages("b").is_empty());

        for n in 0..MAX_SESSIONS {
            memory.add(&n.to_string(), "q".into(), "r".into(), 2);
        }
        assert_eq!(memory.0.len(), MAX_SESSIONS);
        assert!(memory.messages("a").is_empty(), "the oldest session goes first");

        memory.add("big", "x".repeat(MAX_BYTES / 2), String::new(), 9);
        memory.add("big", "y".repeat(MAX_BYTES / 2), String::new(), 9);
        assert!(memory.bytes() <= MAX_BYTES && memory.messages("big")[0]["content"].as_str().unwrap().starts_with('y'));
        memory.add("huge", "x".repeat(MAX_BYTES + 1), String::new(), 9);
        assert!(memory.messages("huge").is_empty() && memory.bytes() <= MAX_BYTES);
    }
}
