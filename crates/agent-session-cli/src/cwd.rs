mod gui;
mod report;
mod style;

use std::path::PathBuf;

use agent_session_core::{git, list, work};
use anyhow::{Context, Result, ensure};
use clap::Parser;

use report::Printer;

/// List the Claude Code / Codex sessions of a folder, and show the command to resume each one.
///
/// In a Git repository, first show which session made the unfinished work: uncommitted changes, feature branches
/// and worktrees.
#[derive(Parser)]
#[command(name = "agent-session-cwd", version)]
struct Args {
    /// The folder to look at
    #[arg(default_value = ".")]
    path: PathBuf,

    /// Sessions to show for each piece of unfinished work
    ///
    /// By default 3, without the ones that wrote only a small part
    #[arg(short = 'n', long, value_parser = clap::value_parser!(u32).range(1..))]
    limit: Option<u32>,

    /// List every session, with old ones and the ones started by a script (`claude -p`, `codex exec`)
    #[arg(short, long)]
    all: bool,

    /// Show the result in a window
    #[arg(long, conflicts_with_all = ["limit", "all"])]
    gui: bool,
}

fn main() -> Result<()> {
    reset_sigpipe();
    let args = Args::parse();
    let folder = args
        .path
        .canonicalize()
        .with_context(|| format!("cannot open {}", args.path.display()))?;
    ensure!(folder.is_dir(), "{} is not a folder", args.path.display());
    if args.gui {
        return gui::open("cwd", &[folder.as_os_str()]);
    }
    if git::is_repository(&folder)? {
        let limit = args.limit.map(|limit| limit as usize);
        work::analyze(&folder, |report| Printer { report, limit }.print())?;
    }
    report::print_list(&folder, &list::sessions_below(&folder), args.all);
    Ok(())
}

/// `agent-session-cwd | head` で panic しないように、SIGPIPE を標準の動作に戻す。
fn reset_sigpipe() {
    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    const SIGPIPE: i32 = 13;
    const SIG_DFL: usize = 0;
    unsafe { signal(SIGPIPE, SIG_DFL) };
}
