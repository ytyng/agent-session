//! Brings the window of a running session to the front, or opens a past one again.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::list::Summary;

const ORCA: &str = "com.stablyai.orca";
const TERMINAL: &str = "com.apple.Terminal";
const ITERM: &str = "com.googlecode.iterm2";
const VS_CODE: [&str; 2] = ["com.microsoft.VSCode", "com.microsoft.VSCodeInsiders"];

/// The app that a session runs in, read from the environment and the terminal of its process.
#[derive(Debug, Default, PartialEq)]
struct Host {
    bundle_id: Option<String>,
    orca_terminal: Option<String>,
    tty: Option<String>,
}

/// Brings a running session to the front. Returns a sentence that says how far it got.
pub fn focus(session: &Summary) -> Result<String> {
    let running = session.running.as_ref().context("the session is not running")?;
    let host = host_of(running.pid)?;
    let app = host
        .bundle_id
        .as_deref()
        .context("cannot tell which app the session runs in")?;

    if app == ORCA
        && let Some(terminal) = &host.orca_terminal
    {
        show_orca_terminal(terminal)?;
        open(&["-b", app])?;
        return Ok("Switched to its tab in Orca".to_string());
    }
    if let (TERMINAL | ITERM, Some(tty)) = (app, &host.tty) {
        run("osascript", &["-e", &select_tab_script(app, tty)])?;
        return Ok("Switched to its terminal tab".to_string());
    }
    if let (true, Some(cwd)) = (VS_CODE.contains(&app), &session.cwd) {
        // VS Code brings the window that has this folder open to the front
        open(&["-b", app, &cwd.to_string_lossy()])?;
        return Ok("Opened the VS Code window of its folder; choose the terminal there".to_string());
    }
    open(&["-b", app])?;
    let title = session.title.as_deref().unwrap_or("(no title)");
    Ok(format!(
        "Opened {app}, which cannot be told which session to show; look for \"{title}\""
    ))
}

/// Resumes a past session in a new Terminal window.
pub fn resume_in_terminal(session: &Summary) -> Result<()> {
    ensure!(session.running.is_none(), "the session is still running");
    let name = format!("agent-session-{}-{}.command", session.id, std::process::id());
    let script = std::env::temp_dir().join(name);
    // A script, because typing into Terminal needs the permission to control it
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&script)?;
    writeln!(file, "#!/bin/sh\nrm -f -- \"$0\"\n{}{}", session.cd, session.resume)?;
    drop(file);
    open(&["-b", TERMINAL, &script.to_string_lossy()])
}

fn host_of(pid: u64) -> Result<Host> {
    let pid = pid.to_string();
    let environment = run("ps", &["eww", "-o", "command=", "-p", &pid])?;
    let tty = run("ps", &["-o", "tty=", "-p", &pid])?;
    Ok(parse_host(&environment, tty.trim()))
}

/// The environment has secrets in it, so only these values are taken out.
fn parse_host(environment: &str, tty: &str) -> Host {
    // The arguments of the process come first, and a prompt in them can look like a variable
    let value = |name: &str| {
        let found = environment
            .split_whitespace()
            .rev()
            .find_map(|word| word.strip_prefix(name)?.strip_prefix('='))?;
        let is_plain = found.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
        (is_plain && !found.is_empty() && !found.starts_with('-')).then(|| found.to_string())
    };
    Host {
        bundle_id: value("__CFBundleIdentifier"),
        orca_terminal: value("ORCA_TERMINAL_HANDLE"),
        tty: tty
            .strip_prefix("tty")
            .filter(|rest| rest.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(|rest| format!("/dev/tty{rest}")),
    }
}

fn show_orca_terminal(terminal: &str) -> Result<()> {
    let orca = crate::ask::find_program("orca").context("the `orca` command is not installed")?;
    let output = run(
        &orca.to_string_lossy(),
        &["terminal", "switch", "--terminal", terminal, "--json"],
    )?;
    let answer: Value = serde_json::from_str(&output).context("cannot read the answer of `orca`")?;
    ensure!(
        answer["ok"] == true,
        "Orca: {}",
        answer["error"]["message"].as_str().unwrap_or("failed")
    );
    ensure!(
        answer["result"]["focus"]["navigated"] != false,
        "no Orca window showed the terminal"
    );
    Ok(())
}

fn select_tab_script(app: &str, tty: &str) -> String {
    let steps = if app == TERMINAL {
        "repeat with w in windows
  repeat with t in tabs of w
    if tty of t is wanted then
      set selected of t to true
      set index of w to 1
      activate
      return
    end if
  end repeat
end repeat"
    } else {
        "repeat with w in windows
  repeat with t in tabs of w
    repeat with s in sessions of t
      if tty of s is wanted then
        select w
        select t
        select s
        activate
        return
      end if
    end repeat
  end repeat
end repeat"
    };
    format!("set wanted to \"{tty}\"\ntell application id \"{app}\"\n{steps}\nend tell\nerror \"no tab has \" & wanted")
}

fn open(args: &[&str]) -> Result<()> {
    run("/usr/bin/open", args).map(|_| ())
}

fn run(program: &str, args: &[&str]) -> Result<String> {
    let name = Path::new(program)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("cannot run {name}"))?;
    if !output.status.success() {
        bail!("{name}: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_is_read_from_the_environment_and_not_from_a_prompt() {
        // Arrange
        let environment = "claude -p ORCA_TERMINAL_HANDLE=fake HOME=/Users/me ORCA_TERMINAL_HANDLE=term_1-a \
                           __CFBundleIdentifier=com.stablyai.orca";

        // Act
        let host = parse_host(environment, "ttys013");

        // Assert
        assert_eq!(host.orca_terminal.as_deref(), Some("term_1-a"));
        assert_eq!(host.bundle_id.as_deref(), Some(ORCA));
        assert_eq!(host.tty.as_deref(), Some("/dev/ttys013"));
        assert_eq!(parse_host("claude __CFBundleIdentifier=a\"b", "??"), Host::default());
    }
}
