//! Lists the sessions that were started in a folder or below it.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::Serialize;

use crate::session::Description;
use crate::text::{display_path, printable, shell_quote};
use crate::trace::Agent;
use crate::{claude, codex, real_path};

/// One conversation that can be resumed.
#[derive(Serialize, Clone, Debug)]
pub struct Summary {
    pub agent: Agent,
    pub id: String,
    pub title: Option<String>,
    /// Where it was started, shortened for display.
    pub folder: Option<String>,
    pub folder_exists: bool,
    pub last_ms: Option<i64>,
    /// Started by `claude -p` or `codex exec`.
    pub non_interactive: bool,
    pub running_pid: Option<u64>,
    /// `cd <folder> && `, or empty when the folder is gone.
    pub cd: String,
    pub resume: String,
}

impl Summary {
    pub fn new(agent: Agent, id: &str, info: Description) -> Summary {
        // resume はどのフォルダでもできるが、エージェントはその時のフォルダで作業を続ける
        let existing = info.cwd.as_ref().filter(|cwd| cwd.exists());
        let quoted = shell_quote(id);
        Summary {
            agent,
            id: id.to_string(),
            title: info.title.map(|title| one_line(&title)),
            folder: info.cwd.as_deref().map(display_path),
            folder_exists: existing.is_some(),
            last_ms: info.last_ms,
            non_interactive: info.non_interactive,
            running_pid: info.running_pid,
            cd: existing.map_or(String::new(), |cwd| {
                format!("cd {} && ", shell_quote(&cwd.to_string_lossy()))
            }),
            resume: match agent {
                Agent::Claude => format!("claude --resume {quoted}"),
                Agent::Codex if info.archived => {
                    format!("codex unarchive {quoted} && codex resume {quoted}")
                }
                Agent::Codex => format!("codex resume {quoted}"),
            },
        }
    }
}

/// A prompt used as a title can be many pages long.
fn one_line(title: &str) -> String {
    const MAX_CHARS: usize = 300;
    let words: Vec<&str> = title.split_whitespace().collect();
    printable(&words.join(" ")).chars().take(MAX_CHARS).collect()
}

/// The sessions started in `folder` or below it, the latest first.
pub fn sessions_below(folder: &Path) -> Vec<Summary> {
    let folder = real_path(folder);
    let is_below = |cwd: &Path| real_path(cwd).starts_with(&folder);

    let claude_dir = claude::config_dir();
    let running = claude::running(&claude_dir);
    let mut found: Vec<Summary> = claude::logs_below(&claude_dir, &folder)
        .into_par_iter()
        .with_max_len(1)
        .filter_map(|(id, file)| {
            let info = claude::describe(&claude_dir, &file, &id, &running)?;
            info.cwd
                .as_deref()
                .is_some_and(is_below)
                .then(|| Summary::new(Agent::Claude, &id, info))
        })
        .collect();

    let codex_dir = codex::home_dir();
    let names = codex::thread_names(&codex_dir);
    let logs: Vec<PathBuf> = codex::log_files(&codex_dir);
    found.par_extend(logs.par_iter().filter_map(|file| {
        let (id, cwd) = codex::origin(file)?;
        if !is_below(&cwd) {
            return None;
        }
        let info = codex::describe(file, names.get(&id))?;
        Some(Summary::new(Agent::Codex, &id, info))
    }));

    found.sort_by_key(|session| Reverse(session.last_ms));
    found
}
