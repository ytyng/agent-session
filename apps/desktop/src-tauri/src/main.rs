#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::Mutex;

use agent_session_core::ask::{self, Answer, Turn};
use agent_session_core::list::{self, Summary};
use agent_session_core::search::{self, Hit};
use agent_session_core::text::display_path;
use agent_session_core::trace::Agent;
use agent_session_core::{Error, git, switch, work};
use tauri::{State, WebviewUrl, WebviewWindowBuilder};

/// What the window shows, given by the first argument.
enum View {
    Cwd(PathBuf),
    Local,
}

struct Window {
    view: View,
    /// The list that the page has. The page names a session by its id only, so it cannot make this app run anything else.
    listed: Mutex<Vec<Summary>>,
}

impl Window {
    fn listed(&self) -> Vec<Summary> {
        self.listed.lock().expect("list lock").clone()
    }

    /// Read again, because a session can have been closed since the list was made.
    fn current(&self, agent: Agent, id: &str) -> Result<Summary, String> {
        let all = list::all_sessions();
        let found = all
            .into_iter()
            .find(|session| session.agent == agent && session.id == id);
        found.ok_or_else(|| "the log of this session is gone".to_string())
    }
}

fn text(error: Error) -> String {
    format!("{error:#}")
}

// The commands are async because reading the logs takes seconds, and a plain command runs on the main thread.

#[tauri::command(async)]
fn view(window: State<Window>) -> &'static str {
    match window.view {
        View::Cwd(_) => "cwd",
        View::Local => "local",
    }
}

#[tauri::command(async)]
fn folder(window: State<Window>) -> String {
    match &window.view {
        View::Cwd(folder) => display_path(folder),
        View::Local => String::new(),
    }
}

#[tauri::command(async)]
fn sessions(window: State<Window>) -> Vec<Summary> {
    let found = match &window.view {
        View::Cwd(folder) => list::sessions_below(folder),
        View::Local => list::all_sessions(),
    };
    *window.listed.lock().expect("list lock") = found.clone();
    found
}

#[tauri::command(async)]
fn unfinished_work(window: State<Window>) -> Result<Option<work::View>, String> {
    let View::Cwd(folder) = &window.view else {
        return Ok(None);
    };
    if !git::is_repository(folder).map_err(text)? {
        return Ok(None);
    }
    work::analyze(folder, work::View::new).map(Some).map_err(text)
}

#[tauri::command(async)]
fn search(window: State<Window>, query: String) -> Vec<Hit> {
    search::search(&window.listed(), &query)
}

#[tauri::command(async)]
fn agents() -> Vec<Agent> {
    ask::installed()
}

#[tauri::command(async)]
fn ask_agent(window: State<Window>, agent: Agent, history: Vec<Turn>, question: String) -> Result<Answer, String> {
    ask::ask(agent, &window.listed(), &history, &question).map_err(text)
}

#[tauri::command(async)]
fn switch_to(window: State<Window>, agent: Agent, id: String) -> Result<String, String> {
    switch::focus(&window.current(agent, &id)?).map_err(text)
}

#[tauri::command(async)]
fn resume(window: State<Window>, agent: Agent, id: String) -> Result<(), String> {
    switch::resume_in_terminal(&window.current(agent, &id)?).map_err(text)
}

/// `agent-session-gui cwd <folder>` or `agent-session-gui local`. Opened from the Finder it has no arguments.
fn view_from_args() -> View {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(name), Some(folder)) if name == "cwd" => View::Cwd(PathBuf::from(folder)),
        _ => View::Local,
    }
}

fn main() {
    let shown = view_from_args();
    let title = match &shown {
        View::Cwd(folder) => format!("{} - Agent Session", display_path(folder)),
        View::Local => "Agent Session".to_string(),
    };
    tauri::Builder::default()
        .manage(Window {
            view: shown,
            listed: Mutex::default(),
        })
        .invoke_handler(tauri::generate_handler![
            view,
            folder,
            sessions,
            unfinished_work,
            search,
            agents,
            ask_agent,
            switch_to,
            resume
        ])
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title(title)
                .inner_size(960.0, 720.0)
                .min_inner_size(520.0, 360.0)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("cannot start the window");
}
