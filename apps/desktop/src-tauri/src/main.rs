#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use agent_session_core::list::{self, Summary};
use agent_session_core::text::display_path;
use agent_session_core::{git, home, work};
use tauri::{State, WebviewUrl, WebviewWindowBuilder};

/// The folder that this window shows.
struct Folder(PathBuf);

// The commands are async because reading the logs takes seconds, and a plain command runs on the main thread.

#[tauri::command(async)]
fn folder(shown: State<Folder>) -> String {
    display_path(&shown.0)
}

#[tauri::command(async)]
fn sessions(shown: State<Folder>) -> Vec<Summary> {
    list::sessions_below(&shown.0)
}

#[tauri::command(async)]
fn unfinished_work(shown: State<Folder>) -> Result<Option<work::View>, String> {
    let view = || {
        if !git::is_repository(&shown.0)? {
            return Ok(None);
        }
        work::analyze(&shown.0, work::View::new).map(Some)
    };
    view().map_err(|error: agent_session_core::Error| format!("{error:#}"))
}

/// `agent-session-gui cwd <folder>`. Opened from the Finder it has no arguments and shows the home folder.
fn folder_from_args() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(view), Some(folder)) if view == "cwd" => PathBuf::from(folder),
        _ => home(),
    }
}

fn main() {
    let path = folder_from_args();
    let title = format!("{} - Agent Session", display_path(&path));
    tauri::Builder::default()
        .manage(Folder(path))
        .invoke_handler(tauri::generate_handler![folder, sessions, unfinished_work])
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
