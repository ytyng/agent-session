use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use memchr::memmem;
use serde_json::Value;

use crate::session::{Description, Running};
use crate::shell;
use crate::trace::{
    Agent, Edit, LineFilter, ShellCommand, Source, Trace, commit_shas, is_session_id, lines_of, shown_shas, split_diff,
};

pub fn home_dir() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::home().join(".codex"))
}

pub fn log_files(home: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    crate::collect_files(&home.join("sessions"), &mut files);
    crate::collect_files(&home.join("archived_sessions"), &mut files);
    files.retain(|path| {
        let name = path.to_string_lossy();
        name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")
    });
    files
}

pub(crate) fn read(file: &Path) -> Option<Vec<u8>> {
    let data = fs::read(file).ok()?;
    if file.extension().is_some_and(|ext| ext == "zst") {
        return zstd::decode_all(data.as_slice()).ok();
    }
    Some(data)
}

fn session_meta(data: &[u8]) -> Option<Value> {
    let line = crate::lines(data).next()?;
    let mut record: Value = serde_json::from_slice(line).ok()?;
    (record["type"] == "session_meta").then(|| record["payload"].take())
}

/// The first line of a log, without reading the rest: a log can be over 100 MB.
fn first_line(file: &Path) -> Option<Vec<u8>> {
    let opened = File::open(file).ok()?;
    let reader: Box<dyn Read> = if file.extension().is_some_and(|ext| ext == "zst") {
        Box::new(zstd::Decoder::new(opened).ok()?)
    } else {
        Box::new(opened)
    };
    let mut line = Vec::new();
    BufReader::new(reader).read_until(b'\n', &mut line).ok()?;
    Some(line)
}

/// The id and the cwd of a conversation. None for a subagent, which cannot be resumed.
pub fn origin(file: &Path) -> Option<(String, PathBuf)> {
    let meta = session_meta(&first_line(file)?)?;
    if !meta["source"]["subagent"].is_null() {
        return None;
    }
    let id = meta["id"].as_str().filter(|id| is_session_id(id))?;
    Some((id.to_string(), PathBuf::from(meta["cwd"].as_str()?)))
}

pub fn scan(file: &Path, filter: &LineFilter) -> Option<Trace> {
    let data = read(file)?;
    let meta = session_meta(&data)?;
    let spawned = &meta["source"]["subagent"];
    // guardian はコマンドの許可を判定するだけの内部スレッド
    if spawned["other"] == "guardian" {
        return None;
    }
    let id = meta["id"].as_str().filter(|id| is_session_id(id))?;
    let mut trace = Trace::new(Agent::Codex, id.to_string(), file);
    trace.is_subagent = !spawned.is_null();
    trace.parent_id = meta["parent_thread_id"]
        .as_str()
        .or(spawned["thread_spawn"]["parent_thread_id"].as_str())
        .filter(|id| is_session_id(id))
        .map(str::to_string);
    if let (Some(cwd), Some(at)) = (
        meta["cwd"].as_str(),
        meta["timestamp"].as_str().and_then(crate::trace::parse_time),
    ) {
        trace.visit(cwd, meta["git"]["branch"].as_str().unwrap_or(""), at);
    }

    let command = memmem::Finder::new("\"CommandExecution\"");
    let change = memmem::Finder::new("\"FileChange\"");
    for (_, line) in filter.matching_lines(&data) {
        if command.find(line).is_none() && change.find(line).is_none() {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let payload = &record["payload"];
        let item = &payload["item"];
        let start_ms = payload["started_at_ms"].as_i64();
        let end_ms = payload["completed_at_ms"].as_i64();
        let Some(end_ms) = end_ms.or(start_ms) else {
            continue;
        };
        let start_ms = start_ms.unwrap_or(end_ms);
        match item["type"].as_str() {
            Some("FileChange") if item["status"] == "completed" => {
                trace.edits.extend(file_changes(item, start_ms, end_ms));
            }
            Some("CommandExecution") => {
                let cwd = file_url_path(item["cwd"].as_str().unwrap_or(""));
                trace.visit(&cwd, "", end_ms);
                if item["status"] == "declined" {
                    continue;
                }
                let text = command_text(&item["command"]);
                let output = item["aggregated_output"].as_str().unwrap_or("");
                let command = ShellCommand {
                    steps: shell::parse(&text, Path::new(&cwd)),
                    text,
                    start_ms,
                    end_ms,
                    commit_shas: commit_shas(output),
                    shown_shas: shown_shas(output),
                    failed: item["status"] == "failed",
                    has_diff: false,
                };
                trace.edits.extend(command.inferred_edits());
                trace.commands.push(command);
            }
            _ => {}
        }
    }
    Some(trace)
}

fn command_text(command: &Value) -> String {
    match command {
        Value::String(text) => text.clone(),
        Value::Array(words) => words.last().and_then(Value::as_str).unwrap_or("").to_string(),
        _ => String::new(),
    }
}

fn file_changes(item: &Value, start_ms: i64, end_ms: i64) -> Vec<Edit> {
    let mut edits = Vec::new();
    for (path, change) in item["changes"].as_object().into_iter().flatten() {
        let content = || lines_of(change["content"].as_str().unwrap_or(""));
        let kind = change["type"].as_str();
        let (added, removed) = match kind {
            Some("add") => (content(), Vec::new()),
            Some("delete") => (Vec::new(), content()),
            _ => split_diff(change["unified_diff"].as_str().unwrap_or("").lines()),
        };
        let moved_to = change["move_path"].as_str();
        if moved_to.is_some() {
            edits.push(Edit {
                path: PathBuf::from(path),
                start_ms,
                end_ms,
                deleted: true,
                ..Default::default()
            });
        }
        edits.push(Edit {
            path: PathBuf::from(moved_to.unwrap_or(path)),
            start_ms,
            end_ms,
            added,
            removed,
            deleted: kind == Some("delete"),
            source: Source::Recorded,
        });
    }
    edits
}

fn file_url_path(url: &str) -> String {
    let Some(encoded) = url.strip_prefix("file://") else {
        return url.to_string();
    };
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = encoded.get(at + 1..at + 3);
        let byte = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[at], byte) {
            (b'%', Some(byte)) => {
                decoded.push(byte);
                at += 3;
            }
            (byte, _) => {
                decoded.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// 同じスレッドの名前は追記で更新されるので、後の行を優先する。
pub fn thread_names(home: &Path) -> HashMap<String, String> {
    let data = fs::read(home.join("session_index.jsonl")).unwrap_or_default();
    crate::lines(&data)
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .filter_map(|record| {
            Some((
                record["id"].as_str()?.to_string(),
                record["thread_name"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// The sessions that are open now. Codex writes no list of them, but it keeps the log of an open session open.
pub fn running() -> HashMap<String, Running> {
    let output = Command::new("/usr/sbin/lsof")
        .args(["-w", "-c", "codex", "-Fpn"])
        .output();
    let listing = output.map(|output| output.stdout).unwrap_or_default();
    parse_open_logs(&String::from_utf8_lossy(&listing))
}

/// `p<pid>` is followed by one `n<path>` for each file of that process.
fn parse_open_logs(listing: &str) -> HashMap<String, Running> {
    const ID_LENGTH: usize = 36;
    let mut pid = None;
    let mut found = HashMap::new();
    for line in listing.lines() {
        if let Some(number) = line.strip_prefix('p') {
            pid = number.parse().ok();
        } else if let (Some(path), Some(pid)) = (line.strip_prefix('n'), pid) {
            let name = path.rsplit('/').next().unwrap_or(path);
            let stem = name
                .strip_prefix("rollout-")
                .and_then(|name| name.strip_suffix(".jsonl"));
            let id = stem.and_then(|stem| stem.get(stem.len().checked_sub(ID_LENGTH)?..));
            if let Some(id) = id.filter(|id| is_session_id(id)) {
                found.insert(id.to_string(), Running { pid, status: None });
            }
        }
    }
    found
}

pub fn describe(file: &Path, name: Option<&String>, running: &HashMap<String, Running>) -> Option<Description> {
    let data = read(file)?;
    let meta = session_meta(&data)?;
    let first_prompt = || {
        crate::lines(&data)
            .filter(|line| memmem::find(line, b"\"UserMessage\"").is_some())
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .find_map(|record| {
                let content = record["payload"]["item"]["content"].as_array()?;
                Some(content.iter().find_map(|part| part["text"].as_str())?.to_string())
            })
    };
    Some(Description {
        title: name.cloned().or_else(first_prompt),
        cwd: meta["cwd"].as_str().map(PathBuf::from),
        last_ms: crate::last_timestamp(&data),
        non_interactive: meta["source"] == "exec",
        archived: file.components().any(|part| part.as_os_str() == "archived_sessions"),
        running: running.get(meta["id"].as_str()?).cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_logs_are_read_with_the_process_before_them() {
        // Arrange
        let id = "01a252f9-2281-7332-8b48-86b22ffd5c2e";
        let log = format!("/h/.codex/sessions/2026/12/31/rollout-2026-12-31T10-00-00-{id}.jsonl");
        let listing = format!("p10\nn/dev/null\np20\nn/h/rollout-x.jsonl\nn{log}\n");

        // Act
        let found = parse_open_logs(&listing);

        // Assert
        assert_eq!(found.len(), 1);
        assert_eq!(found[id].pid, 20);
    }

    #[test]
    fn file_url_is_decoded() {
        assert_eq!(file_url_path("file:///a/%E6%97%A5%20x"), "/a/日 x");
        assert_eq!(file_url_path("/plain/100%"), "/plain/100%");
        assert_eq!(file_url_path("file:///a/100%"), "/a/100%");
    }

    #[test]
    fn moved_file_is_a_deletion_and_an_edit() {
        // Arrange
        let item = serde_json::json!({"changes": {"/r/old.rs": {
            "type": "update", "move_path": "/r/new.rs",
            "unified_diff": "@@ -1 +1 @@\n-fn before() {}\n+fn after() {}\n"
        }}});

        // Act
        let edits = file_changes(&item, 1, 2);

        // Assert
        assert_eq!(edits.len(), 2);
        assert!(edits[0].deleted && edits[0].path == Path::new("/r/old.rs"));
        assert_eq!(edits[1].path, Path::new("/r/new.rs"));
        assert_eq!(edits[1].added, ["fn after() {}"]);
    }
}
