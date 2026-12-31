use std::path::Path;

use agent_session_core::evidence::{Evidence, Target};
use agent_session_core::git::{self, Branch, FileChange, Worktree};
use agent_session_core::list::Summary;
use agent_session_core::text::{count, display_path, printable};
use agent_session_core::trace::Agent;
use agent_session_core::work::{Report, reasons};
use chrono::{Local, TimeZone};

use crate::style::{self, paint};

const MAX_FILES: usize = 8;
const DEFAULT_LIMIT: usize = 3;
const DEFAULT_LISTED: usize = 10;
const MAX_TITLE_CHARS: usize = 70;
const BAR_CELLS: usize = 16;

/// The sessions started in the folder. Without `all`, only the latest ones that a person talked with.
pub fn print_list(folder: &Path, sessions: &[Summary], all: bool) {
    let title = format!("Sessions started in {}", display_path(folder));
    println!("\n{}", heading(style::BLUE, &title));
    if sessions.is_empty() {
        println!("  {}", paint(style::DIM, "none found"));
        return;
    }
    let (talks, scripted): (Vec<_>, Vec<_>) = sessions.iter().partition(|session| all || !session.non_interactive);
    let limit = if all { talks.len() } else { DEFAULT_LISTED };
    for (index, session) in talks.iter().take(limit).enumerate() {
        print_title(index + 1, session);
        if let Some(folder) = &session.folder {
            println!("     {}", paint(style::DIM, &format!("in {folder}")));
        }
        print_resume(session);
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

pub struct Printer<'a> {
    pub report: &'a Report<'a>,
    /// None の時は既定の数だけ出し、わずかに書いただけのセッションを省く。
    pub limit: Option<usize>,
}

impl Printer<'_> {
    pub fn print(&self) {
        println!(
            "{}  {}",
            paint(style::BOLD, &display_path(&self.report.repo.root)),
            paint(
                style::DIM,
                &format!("(default branch: {})", self.report.repo.default_branch)
            )
        );
        if self.report.found.is_empty() {
            let message = "No unfinished work: no uncommitted changes, feature branches or extra worktrees.";
            println!("\n{}", paint(style::GREEN, message));
        }
        let (known, unknown): (Vec<_>, Vec<_>) = self.report.found.iter().partition(|(target, ranked)| {
            // 古いブランチが大量にあるリポジトリで、見つからなかったものが画面を埋めないようにする
            !ranked.is_empty() || !matches!(target, Target::Branch { worktree: None, .. })
        });
        for (target, ranked) in known {
            self.print_target(target, ranked);
        }
        if !unknown.is_empty() {
            println!("\n{}", heading(style::GRAY, "Branches with no session found"));
            for (target, _) in unknown {
                if let Target::Branch { branch, .. } = target {
                    println!("    {}  {}", branch.name, branch_note(branch));
                }
            }
        }
        self.print_empty_branches();
    }

    fn print_empty_branches(&self) {
        let names = self.report.empty_branches();
        if !names.is_empty() {
            println!(
                "\n{}",
                heading(style::GRAY, "Branches with nothing of their own (merged or empty)")
            );
            println!("    {}", paint(style::DIM, &names.join(", ")));
        }
    }

    fn print_target(&self, target: &Target, ranked: &[(usize, Evidence)]) {
        println!();
        match target {
            Target::Changes { worktree, files, .. } => {
                let title = format!("Uncommitted changes: {}", count(files.len(), "file"));
                println!("{}  in {}", heading(style::YELLOW, &title), place(worktree));
                print_files(files);
                if let Some(at) = target.last_change_ms() {
                    println!("    {}", paint(style::DIM, &format!("last saved {}", when(at))));
                }
            }
            Target::Branch { branch, worktree } => {
                let title = match branch.name.as_str() {
                    git::DETACHED => "Commits on a detached HEAD".to_string(),
                    name => format!("Branch {name}"),
                };
                println!("{}  {}", heading(style::MAGENTA, &title), branch_note(branch));
                if let Some(worktree) = worktree {
                    println!("    checked out in {}", display_path(&worktree.path));
                }
            }
            Target::Worktree(worktree) => {
                println!("{}  {}", heading(style::BLUE, "Worktree"), place(worktree));
                if !worktree.path.exists() {
                    let note = "the folder is gone; `git worktree prune` removes this entry";
                    println!("    {}", paint(style::YELLOW, note));
                }
            }
        }

        if ranked.is_empty() {
            let note = "No session found. It may be manual work, or the log may be deleted already.";
            println!("  {}", paint(style::RED, note));
            if let Some(oldest) = self.report.oldest_claude_log
                && target.last_change_ms().is_some_and(|at| at < oldest)
            {
                let note = format!("This work is older than the oldest Claude Code log ({}).", when(oldest));
                println!("  {}", paint(style::DIM, &note));
            }
            return;
        }
        if !ranked[0].1.is_strong() {
            let note = "No session is known to have made this. These only had it open:";
            println!("  {}", paint(style::YELLOW, note));
        }
        let mut shown = 0;
        for (index, evidence) in ranked {
            if shown == self.limit.unwrap_or(DEFAULT_LIMIT) {
                break;
            }
            if evidence.is_minor && self.limit.is_none() {
                continue;
            }
            let session = &self.report.sessions[*index];
            shown += 1;
            match self.report.describe(session) {
                Some(session) => print_session(shown, &session, evidence),
                None => {
                    // サブエージェントのログだけが残り、会話のログが消えていることがある
                    println!("  {shown}. {}", paint(style::BOLD, &printable(&session.id)));
                    println!("     {}", explain(evidence).join(", "));
                    let note = "its main log is gone, so it cannot be resumed";
                    println!("     {}", paint(style::YELLOW, note));
                }
            }
        }
        if ranked.len() > shown {
            let note = format!("... {} more (use -n)", ranked.len() - shown);
            println!("  {}", paint(style::DIM, &note));
        }
    }
}

fn print_session(number: usize, session: &Summary, evidence: &Evidence) {
    print_title(number, session);
    println!("     {}{}", share_bar(evidence), explain(evidence).join(", "));
    print_resume(session);
}

fn print_title(number: usize, session: &Summary) {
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

fn print_resume(session: &Summary) {
    if let Some(pid) = session.running_pid {
        let note = format!("still running (pid {pid}): use its terminal instead of resuming");
        println!("     {}", paint(style::ALERT, &note));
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

fn explain(evidence: &Evidence) -> Vec<String> {
    let mut found = reasons(evidence, |number| paint(style::STRONG, &number));
    if found.is_empty() {
        found.push(paint(style::DIM, "was open here, no edits found"));
    }
    found
}

/// 今の差分のうち、そのセッションが書いた行の割合。色の無い出力では数字だけで足りるので出さない。
fn share_bar(evidence: &Evidence) -> String {
    if !style::enabled() || evidence.lines == 0 {
        return String::new();
    }
    let filled = filled_cells(evidence.lines, evidence.total_lines);
    format!(
        "{}{} ",
        paint(style::GREEN, &"█".repeat(filled)),
        paint(style::GRAY, &"░".repeat(BAR_CELLS - filled))
    )
}

/// 少しでも書いていれば 1 マスは塗り、全部の時だけ全マスを塗る。
fn filled_cells(part: usize, total: usize) -> usize {
    if part >= total {
        return BAR_CELLS;
    }
    (part * BAR_CELLS / total).max(1)
}

fn print_files(files: &[FileChange]) {
    for file in files.iter().take(MAX_FILES) {
        let color = match file.status {
            'D' => style::RED,
            'A' | '?' => style::GREEN,
            _ => style::YELLOW,
        };
        println!(
            "    {} {}",
            paint(color, &file.status.to_string()),
            printable(&file.rel)
        );
    }
    if files.len() > MAX_FILES {
        let note = format!("... {} more", files.len() - MAX_FILES);
        println!("    {}", paint(style::DIM, &note));
    }
}

fn place(worktree: &Worktree) -> String {
    let branch = worktree.branch.as_deref().unwrap_or("detached HEAD");
    format!(
        "{} {}",
        display_path(&worktree.path),
        paint(style::MAGENTA, &format!("[{branch}]"))
    )
}

fn branch_note(branch: &Branch) -> String {
    let gone = if branch.upstream_gone {
        paint(style::YELLOW, ", remote branch is gone (probably merged)")
    } else {
        String::new()
    };
    let last = branch.commits.first().map_or(String::new(), |commit| {
        format!(", last commit {}", when(commit.committer_s * 1000))
    });
    let commits = count(branch.commits.len(), "commit");
    format!(
        "{}{gone}{}",
        paint(style::DIM, &format!("({commits}{last}")),
        paint(style::DIM, ")")
    )
}

fn short_title(title: &str) -> String {
    if title.chars().count() <= MAX_TITLE_CHARS {
        return title.to_string();
    }
    title.chars().take(MAX_TITLE_CHARS).chain(['…']).collect()
}

fn when(at_ms: i64) -> String {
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

fn heading(color: &str, title: &str) -> String {
    let title = paint(&format!("{};{color}", style::BOLD), title);
    if style::enabled() {
        format!("{} {title}", paint(color, "●"))
    } else {
        title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_is_full_only_for_all_lines_and_never_empty() {
        assert_eq!(filled_cells(1, 5000), 1);
        assert_eq!(filled_cells(50, 100), BAR_CELLS / 2);
        assert_eq!(filled_cells(4999, 5000), BAR_CELLS - 1);
        assert_eq!(filled_cells(58, 58), BAR_CELLS);
    }
}
