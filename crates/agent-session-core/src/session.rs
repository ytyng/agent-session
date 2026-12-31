use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::trace::{Agent, Trace};

/// サブエージェントのログも含めて、1 つの resume できる会話にまとめたもの。
pub struct Session {
    pub agent: Agent,
    pub id: String,
    pub traces: Vec<Trace>,
}

#[derive(Default)]
pub struct Description {
    pub title: Option<String>,
    pub cwd: Option<PathBuf>,
    pub last_ms: Option<i64>,
    pub non_interactive: bool,
    pub archived: bool,
    pub running: Option<Running>,
}

/// The process that has a session open.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Running {
    pub pid: u64,
    /// `busy`, `idle` and so on. Codex does not tell.
    pub status: Option<String>,
}

impl Session {
    /// 題名や cwd を読むためのログ。
    pub fn main_file(&self) -> &Path {
        let main = self.traces.iter().find(|trace| !trace.is_subagent);
        &main.unwrap_or(&self.traces[0]).file
    }
}

pub fn group(traces: Vec<Trace>) -> Vec<Session> {
    let parents: HashMap<String, String> = traces
        .iter()
        .filter_map(|trace| Some((trace.session_id.clone(), trace.parent_id.clone()?)))
        .collect();
    let mut sessions: HashMap<(Agent, String), Vec<Trace>> = HashMap::new();
    for trace in traces {
        let mut root = trace.session_id.clone();
        // ログが壊れていて親子が循環していても止まるように、回数を限る
        for _ in 0..16 {
            match parents.get(&root) {
                Some(parent) => root = parent.clone(),
                None => break,
            }
        }
        sessions.entry((trace.agent, root)).or_default().push(trace);
    }
    sessions
        .into_iter()
        .map(|((agent, id), traces)| Session { agent, id, traces })
        .collect()
}
