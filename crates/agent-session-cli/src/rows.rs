//! The lines that every tool prints for a session.

use agent_session_core::list::Summary;
use agent_session_core::trace::Agent;
use chrono::{Local, TimeZone};

use crate::style::{self, paint};

const DEFAULT_LISTED: usize = 10;
const MAX_TITLE_CHARS: usize = 70;

/// Without `all`, only the latest ones that a person talked with. `note` is an extra line for one session.
pub fn print_list<T>(items: &[T], all: bool, session: impl Fn(&T) -> &Summary, note: impl Fn(&T) -> Option<String>) {
    if items.is_empty() {
        println!("  {}", paint(style::DIM, "none found"));
        return;
    }
    let (talks, scripted): (Vec<_>, Vec<_>) = items
        .iter()
        .partition(|item| all || !session(item).non_interactive || session(item).running.is_some());
    let limit = if all { talks.len() } else { DEFAULT_LISTED };
    for (index, item) in talks.iter().take(limit).enumerate() {
        print_title(index + 1, session(item));
        if let Some(folder) = &session(item).folder {
            println!("     {}", paint(style::DIM, &format!("in {folder}")));
        }
        if let Some(note) = note(item) {
            println!("     {}", paint(style::GREEN, &note));
        }
        print_resume(session(item));
    }
    let mut hidden = Vec::new();
    if talks.len() > limit {
        hidden.push(format!("{} older", talks.len() - limit));
    }
    if !scripted.is_empty() {
        hidden.push(format!("{} started by a script", scripted.len()));
    }
    if !hidden.is_empty() {
        let note = format!("... {} (use --all)", hidden.join(", "));
        println!("  {}", paint(style::DIM, &note));
    }
}

pub fn print_title(number: usize, session: &Summary) {
    let (color, agent) = match (session.agent, session.non_interactive) {
        (Agent::Claude, false) => (style::CLAUDE, "Claude Code"),
        (Agent::Claude, true) => (style::CLAUDE, "Claude Code (claude -p)"),
        (Agent::Codex, false) => (style::CODEX, "Codex"),
        (Agent::Codex, true) => (style::CODEX, "Codex (codex exec)"),
    };
    let title = session.title.as_deref().map_or("(no title)".into(), short_title);
    println!(
        "  {} {}  {}",
        paint(style::BOLD, &format!("{number}.")),
        paint(color, agent),
        paint(style::BOLD, &title)
    );
    if let Some(at) = session.last_ms {
        println!("     {}", paint(style::DIM, &format!("last active {}", when(at))));
    }
}

/// The command to continue with it.
pub fn print_resume(session: &Summary) {
    if let Some(running) = &session.running {
        let status = running
            .status
            .as_deref()
            .map_or(String::new(), |status| format!(", {status}"));
        println!(
            "     {}",
            paint(style::ALERT, &format!("running (pid {}{status})", running.pid))
        );
        // Resuming would open the same conversation twice
        let id = session.id.get(..13).unwrap_or(&session.id);
        println!(
            "     {}",
            paint(style::COMMAND, &format!("agent-session-local --switch {id}"))
        );
        return;
    }
    println!(
        "     {}{}",
        paint(style::CYAN, &session.cd),
        paint(style::COMMAND, &session.resume)
    );
    if let (Some(folder), false) = (&session.folder, session.folder_exists) {
        let note = format!("its folder {folder} is gone, so this resumes in the current folder");
        println!("     {}", paint(style::YELLOW, &note));
    }
}

fn short_title(title: &str) -> String {
    if title.chars().count() <= MAX_TITLE_CHARS {
        return title.to_string();
    }
    title.chars().take(MAX_TITLE_CHARS).chain(['…']).collect()
}

pub fn when(at_ms: i64) -> String {
    let Some(time) = Local.timestamp_millis_opt(at_ms).single() else {
        return "unknown".to_string();
    };
    let minutes = (Local::now() - time).num_minutes();
    let ago = match minutes {
        ..60 => format!("{} min ago", minutes.max(0)),
        60..2880 => format!("{} hours ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    };
    format!("{} ({ago})", time.format("%Y-%m-%d %H:%M"))
}
