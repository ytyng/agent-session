//! Lists the sessions of this machine or of one folder.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::Serialize;

use crate::session::{Description, Running};
use crate::text::{display_path, one_line, shell_quote};
use crate::trace::Agent;
use crate::{claude, codex, real_path};

/// A prompt used as a title can be many pages long.
const MAX_TITLE: usize = 300;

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
    pub running: Option<Running>,
    /// `cd <folder> && `, or empty when the folder is gone.
    pub cd: String,
    pub resume: String,
    #[serde(skip)]
    pub file: PathBuf,
    #[serde(skip)]
    pub cwd: Option<PathBuf>,
}

impl Summary {
    pub fn new(agent: Agent, id: &str, file: &Path, info: Description) -> Summary {
        // resume はどのフォルダでもできるが、エージェントはその時のフォルダで作業を続ける
        let existing = info.cwd.as_ref().filter(|cwd| cwd.exists());
        let quoted = shell_quote(id);
        Summary {
            agent,
            id: id.to_string(),
            title: info.title.map(|title| one_line(&title, MAX_TITLE)),
            folder: info.cwd.as_deref().map(display_path),
            folder_exists: existing.is_some(),
            last_ms: info.last_ms,
            non_interactive: info.non_interactive,
            running: info.running,
            cd: existing.map_or(String::new(), |cwd| {
                format!("cd {} && ", shell_quote(&cwd.to_string_lossy()))
            }),
            file: file.to_path_buf(),
            cwd: existing.cloned(),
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

/// The sessions started in `folder` or below it, the latest first.
pub fn sessions_below(folder: &Path) -> Vec<Summary> {
    sessions(Some(&real_path(folder)))
}

/// Every session of this machine, the latest first.
pub fn all_sessions() -> Vec<Summary> {
    sessions(None)
}

fn sessions(folder: Option<&Path>) -> Vec<Summary> {
    let is_inside = |cwd: Option<&Path>| match (folder, cwd) {
        (None, _) => true,
        (Some(folder), Some(cwd)) => real_path(cwd).starts_with(folder),
        (Some(_), None) => false,
    };

    let claude_dir = claude::config_dir();
    let running = claude::running(&claude_dir);
    let mut found: Vec<Summary> = claude::conversation_logs(&claude_dir, folder)
        .into_par_iter()
        .with_max_len(1)
        .filter_map(|(id, file)| {
            let info = claude::describe(&claude_dir, &file, &id, &running)?;
            // A log without a cwd has no conversation in it
            (info.cwd.is_some() && is_inside(info.cwd.as_deref()))
                .then(|| Summary::new(Agent::Claude, &id, &file, info))
        })
        .collect();

    let codex_dir = codex::home_dir();
    let names = codex::thread_names(&codex_dir);
    let running = codex::running();
    let logs: Vec<PathBuf> = codex::log_files(&codex_dir);
    found.par_extend(logs.par_iter().filter_map(|file| {
        let (id, cwd) = codex::origin(file)?;
        if !is_inside(Some(&cwd)) {
            return None;
        }
        let info = codex::describe(file, names.get(&id), &running)?;
        Some(Summary::new(Agent::Codex, &id, file, info))
    }));

    found.sort_by_key(|session| Reverse(session.last_ms));
    found
}
