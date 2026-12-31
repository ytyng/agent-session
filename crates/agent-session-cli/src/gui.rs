use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

const BINARY: &str = "agent-session-gui";
const IN_BUNDLE: &str = "Agent Session.app/Contents/MacOS/agent-session-gui";

/// Opens the desktop app and returns at once. `view` is the name of the tool, which the app reads as its first argument.
pub fn open(view: &str, args: &[&OsStr]) -> Result<()> {
    let binary = find().context("Agent Session.app is not installed; run deploy.sh in the agent-session repository")?;
    Command::new(&binary)
        .arg(view)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Ctrl-C in the terminal must not close the window
        .process_group(0)
        .spawn()
        .with_context(|| format!("cannot start {}", binary.display()))?;
    Ok(())
}

fn find() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()?
        .canonicalize()
        .ok()?
        .with_file_name(BINARY);
    let home = std::env::home_dir().unwrap_or_default();
    [
        beside,
        home.join("Applications").join(IN_BUNDLE),
        PathBuf::from("/Applications").join(IN_BUNDLE),
    ]
    .into_iter()
    .find(|path| path.is_file())
}
