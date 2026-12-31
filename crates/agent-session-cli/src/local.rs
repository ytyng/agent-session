mod gui;
mod rows;
mod sigpipe;
mod style;

use std::os::unix::process::CommandExt;
use std::process::Command;

use agent_session_core::ask;
use agent_session_core::list::{self, Summary};
use agent_session_core::search::search;
use agent_session_core::switch;
use agent_session_core::text::printable;
use agent_session_core::trace::Agent;
use anyhow::{Result, bail};
use clap::{Parser, ValueEnum};

/// List the Claude Code / Codex sessions of this Mac, running and past, search them and switch to one.
#[derive(Parser)]
#[command(name = "agent-session-local", version)]
struct Args {
    /// Words to look for in the title, the folder and the conversation. A session has to have all of them
    words: Vec<String>,

    /// Only the sessions that are running
    #[arg(short, long)]
    running: bool,

    /// Show every session, with old ones and the ones started by a script (`claude -p`, `codex exec`)
    #[arg(short, long)]
    all: bool,

    /// Find sessions with a question, answered by the `claude` or `codex` installed here
    ///
    /// Titles, folders and parts of the conversations of both agents are sent to the agent's service
    #[arg(long, value_name = "QUESTION", conflicts_with_all = ["words", "running", "all"])]
    ask: Option<String>,

    /// The agent that answers `--ask`. By default Claude Code when it is installed
    #[arg(long, requires = "ask")]
    agent: Option<AgentName>,

    /// Bring a running session to the front, or resume a past one here. The start of the id is enough
    #[arg(short, long, value_name = "ID", conflicts_with_all = ["words", "running", "all", "ask"])]
    switch: Option<String>,

    /// Show the sessions in a window
    #[arg(long, conflicts_with_all = ["words", "running", "all", "ask", "switch"])]
    gui: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum AgentName {
    Claude,
    Codex,
}

fn main() -> Result<()> {
    sigpipe::reset();
    let args = Args::parse();
    if args.gui {
        return gui::open("local", &[]);
    }
    let sessions = list::all_sessions();
    if let Some(id) = &args.switch {
        return switch_to(find(&sessions, id)?);
    }
    if let Some(question) = &args.ask {
        let agent = match args.agent {
            Some(AgentName::Claude) => Agent::Claude,
            Some(AgentName::Codex) => Agent::Codex,
            None => ask::default_agent()?,
        };
        let answer = ask::ask(agent, &sessions, &[], question)?;
        println!("{}\n", printable(&answer.reply));
        rows::print_list(
            &answer.results,
            true,
            |found| &found.session,
            |found| Some(found.reason.clone()),
        );
        return Ok(());
    }
    let mut hits = search(&sessions, &args.words.join(" "));
    if args.running {
        hits.retain(|hit| hit.session.running.is_some());
    } else {
        // Running ones first; the sort keeps the latest first within each group
        hits.sort_by_key(|hit| hit.session.running.is_none());
    }
    rows::print_list(
        &hits,
        args.all || args.running,
        |hit| &hit.session,
        |hit| hit.snippet.clone(),
    );
    Ok(())
}

fn find<'a>(sessions: &'a [Summary], id: &str) -> Result<&'a Summary> {
    let mut found = sessions.iter().filter(|session| session.id.starts_with(id));
    match (found.next(), found.next()) {
        (Some(session), None) => Ok(session),
        (Some(_), Some(_)) => bail!("more than one session starts with {id}"),
        (None, _) => bail!("no session starts with {id}"),
    }
}

fn switch_to(session: &Summary) -> Result<()> {
    if session.running.is_some() {
        println!("{}", switch::focus(session)?);
        return Ok(());
    }
    let command = format!("{}{}", session.cd, session.resume);
    // Replaces this process, so that the agent gets the terminal
    Err(Command::new("/bin/sh").arg("-c").arg(command).exec().into())
}
