use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use memchr::memmem;
use serde_json::Value;

use crate::conversation::{self, Speaker};
use crate::session::{Description, Running};
use crate::shell::{self, Restored, Step};
use crate::text::printable;
use crate::trace::{
    Agent, Edit, LineFilter, ShellCommand, Source, Trace, commit_shas, is_session_id, lines_of, parse_time, shown_shas,
    split_diff,
};

pub fn config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::home().join(".claude"))
}

/// `projects/<project>/<session>.jsonl` と、その下の `<session>/subagents/*.jsonl`。
pub fn log_files(config: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    crate::collect_files(&config.join("projects"), &mut files);
    files.retain(|path| path.extension().is_some_and(|ext| ext == "jsonl"));
    files
}

struct PendingTool {
    id: String,
    /// ログの中で、この呼び出しの行が終わる位置
    offset: usize,
    name: String,
    input: Value,
    start_ms: i64,
    cwd: String,
}

pub fn scan(file: &Path, projects: &Path, filter: &LineFilter) -> Option<Trace> {
    let mut inside = file.strip_prefix(projects).ok()?.components().skip(1);
    let first = PathBuf::from(inside.next()?.as_os_str());
    let is_subagent = inside.next().is_some();
    let session_id = first.file_stem()?.to_str()?.to_string();
    if !is_session_id(&session_id) {
        return None;
    }

    let data = fs::read(file).ok()?;
    let mut trace = Trace::new(Agent::Claude, session_id, file);
    trace.is_subagent = is_subagent;
    let mut pending: HashMap<String, PendingTool> = HashMap::new();

    for (offset, line) in filter.matching_lines(&data) {
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match record["type"].as_str() {
            Some("assistant") => {
                visit(&mut trace, &record);
                collect_tool_uses(&record, offset + line.len(), &mut pending);
            }
            Some("user") => {
                visit(&mut trace, &record);
                for result in tool_results(&record) {
                    let Some(id) = result["tool_use_id"].as_str() else {
                        continue;
                    };
                    if !pending.contains_key(id) {
                        find_tool_use(&data[..offset], id, &mut pending);
                    }
                    if let Some(tool) = pending.remove(id) {
                        finish_tool(&mut trace, tool, &record);
                    }
                }
            }
            Some("worktree-state") => {
                let path = record["worktreeSession"]["worktreePath"].as_str();
                trace.entered_worktrees.extend(path.map(PathBuf::from));
            }
            _ => {}
        }
    }

    let log_end_ms = crate::last_timestamp(&data);
    for (id, tool) in pending {
        // 結果の行に対象の語が出てこないコマンドは、ここで結果を探す
        let needle = format!("\"tool_use_id\":\"{id}\"");
        let rest = &data[tool.offset..];
        let found = memmem::find_iter(rest, &needle).find_map(|at| record_at(rest, at, "user"));
        match found {
            Some(record) => finish_tool(&mut trace, tool, &record),
            None => {
                // PC の再起動などで途中で切れた操作。どこまで進んだかは、書かれた行との照合で分かる
                let end_ms = log_end_ms.unwrap_or(tool.start_ms).max(tool.start_ms);
                record_tool(&mut trace, tool, &Value::Null, end_ms, false);
            }
        }
    }
    Some(trace)
}

fn visit(trace: &mut Trace, record: &Value) {
    let (Some(cwd), Some(at)) = (record["cwd"].as_str(), time_of(record)) else {
        return;
    };
    trace.visit(cwd, record["gitBranch"].as_str().unwrap_or(""), at);
}

fn time_of(record: &Value) -> Option<i64> {
    parse_time(record["timestamp"].as_str()?)
}

fn tool_results(record: &Value) -> impl Iterator<Item = &Value> {
    record["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "tool_result")
}

fn collect_tool_uses(record: &Value, offset: usize, pending: &mut HashMap<String, PendingTool>) {
    let Some(start_ms) = time_of(record) else {
        return;
    };
    let blocks = record["message"]["content"].as_array().into_iter().flatten();
    for block in blocks.filter(|block| block["type"] == "tool_use") {
        let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else {
            continue;
        };
        if !matches!(name, "Bash" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
            continue;
        }
        pending.insert(
            id.to_string(),
            PendingTool {
                id: id.to_string(),
                offset,
                name: name.to_string(),
                input: block["input"].clone(),
                start_ms,
                cwd: record["cwd"].as_str().unwrap_or("").to_string(),
            },
        );
    }
}

/// 呼び出しは結果のすぐ前にあるので、後ろから探す。先頭から探すと大きいログで 10 秒以上かかる。
fn find_tool_use(before: &[u8], id: &str, pending: &mut HashMap<String, PendingTool>) {
    let needle = format!("\"id\":\"{id}\"");
    let found = memmem::rfind_iter(before, &needle).find_map(|at| Some((at, record_at(before, at, "assistant")?)));
    if let Some((at, record)) = found {
        collect_tool_uses(&record, at, pending);
    }
}

fn record_at(data: &[u8], at: usize, kind: &str) -> Option<Value> {
    let start = memchr::memrchr(b'\n', &data[..at]).map_or(0, |i| i + 1);
    let end = memchr::memchr(b'\n', &data[at..]).map_or(data.len(), |i| at + i);
    let record: Value = serde_json::from_slice(&data[start..end]).ok()?;
    (record["type"] == kind).then_some(record)
}

fn finish_tool(trace: &mut Trace, tool: PendingTool, record: &Value) {
    let result = &record["toolUseResult"];
    // 許可されなかった操作も、呼び出しとエラーの結果がログに残る
    let refused = result
        .as_str()
        .is_some_and(|text| text.starts_with("User rejected") || text.starts_with("Error: Permission"));
    if refused || record["toolDenialKind"].is_string() {
        return;
    }
    let failed = tool_results(record)
        .filter(|block| block["tool_use_id"] == tool.id.as_str())
        .any(|block| block["is_error"] == true);
    let end_ms = time_of(record).unwrap_or(tool.start_ms);
    record_tool(trace, tool, result, end_ms, failed);
}

fn record_tool(trace: &mut Trace, tool: PendingTool, result: &Value, end_ms: i64, failed: bool) {
    let edit = |path: &str, (added, removed): (Vec<String>, Vec<String>)| Edit {
        path: shell::resolve(Path::new(&tool.cwd), path),
        start_ms: tool.start_ms,
        end_ms,
        added,
        removed,
        ..Default::default()
    };
    if tool.name != "Bash" {
        let path = tool.input["file_path"]
            .as_str()
            .or(tool.input["notebook_path"].as_str());
        if let (Some(path), false) = (path, failed) {
            // 上書きや置き換えで実際に変わった行は、入力ではなく結果にある
            let patch = hunk_lines(&result["structuredPatch"]);
            let lines = if patch.0.is_empty() && patch.1.is_empty() {
                edited_lines(&tool.input)
            } else {
                patch
            };
            trace.edits.push(edit(path, lines));
        }
        return;
    }

    let text = tool.input["command"].as_str().unwrap_or("").to_string();
    let steps = shell::parse(&text, Path::new(&tool.cwd));
    let git = || steps.iter().filter_map(Step::git);
    let restored: Vec<Restored> = git().map(|call| call.restored()).collect();
    let is_restored = |path: &str| restored.iter().any(|paths| paths.contains(Path::new(path)));
    let source = if git().any(|call| call.checks_out_commits()) {
        Source::Mixed
    } else {
        Source::Recorded
    };
    let diff = &result["bashEditDiff"];
    let files = diff["files"].as_array().into_iter().flatten();
    let files: Vec<(&str, &Value)> = files
        .filter_map(|file| Some((file["filePath"].as_str()?, &file["hunks"])))
        .filter(|(path, _)| !is_restored(path))
        .collect();
    for (path, hunks) in &files {
        trace.edits.push(Edit {
            source,
            ..edit(path, hunk_lines(hunks))
        });
    }
    // `files` には件数の上限があり、残りはパスだけが次の 3 つに入る
    let mut is_complete = !files.is_empty();
    for key in ["changedFiles", "createdFiles", "deletedFiles"] {
        let paths = diff[key].as_array().into_iter().flatten();
        let paths = paths.filter_map(Value::as_str).filter(|path| !is_restored(path));
        for path in paths {
            let deleted = key == "deletedFiles";
            let has_lines = files.iter().any(|(seen, _)| *seen == path);
            is_complete &= deleted || has_lines;
            if deleted || !has_lines {
                trace.edits.push(Edit {
                    deleted,
                    source,
                    ..edit(path, Default::default())
                });
            }
        }
    }
    let recorded_sha = result["gitOperation"]["commit"]["sha"].as_str();
    let output = result["stdout"].as_str().unwrap_or("");
    let mut commit_shas = commit_shas(output);
    commit_shas.extend(recorded_sha.map(str::to_string));
    // 混ざった差分より、コマンドの文字列に書かれた行の方が確か
    let has_diff = is_complete && source == Source::Recorded;
    let command = ShellCommand {
        text,
        steps,
        start_ms: tool.start_ms,
        end_ms,
        commit_shas,
        shown_shas: shown_shas(output),
        failed,
        has_diff,
    };
    trace.edits.extend(command.inferred_edits());
    trace.commands.push(command);
}

fn hunk_lines(hunks: &Value) -> (Vec<String>, Vec<String>) {
    let hunks = hunks.as_array().into_iter().flatten();
    let lines = hunks.filter_map(|hunk| hunk["lines"].as_array()).flatten();
    split_diff(lines.filter_map(Value::as_str))
}

fn edited_lines(input: &Value) -> (Vec<String>, Vec<String>) {
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    let multi = input["edits"].as_array().into_iter().flatten();
    for edit in std::iter::once(input).chain(multi) {
        let text = |key: &str| lines_of(edit[key].as_str().unwrap_or(""));
        let (old, new) = (text("old_string"), text("new_string"));
        removed.extend(old.iter().filter(|line| !new.contains(line)).cloned());
        added.extend(new.into_iter().filter(|line| !old.contains(line)));
        added.extend(text("content"));
        added.extend(text("new_source"));
    }
    (added, removed)
}

/// Claude Code が `projects/` の下のフォルダ名を作る時と同じ置き換え。
fn project_dir_name(cwd: &str) -> String {
    cwd.encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => byte as char,
            _ => '-',
        })
        .collect()
}

/// The logs of conversations, without the ones of subagents. With `folder`, only those that may have started in it or
/// below it.
/// The folder name of a log loses the difference between `/`, `.` and `-`, so the caller has to compare the cwd too.
pub fn conversation_logs(config: &Path, folder: Option<&Path>) -> Vec<(String, PathBuf)> {
    // Claude Code cuts a long name and adds a hash
    const MAX_NAME: usize = 200;
    let mut prefix = folder.map_or(String::new(), |folder| project_dir_name(&folder.to_string_lossy()));
    prefix.truncate(MAX_NAME);
    let projects = fs::read_dir(config.join("projects")).into_iter().flatten();
    projects
        .flatten()
        .filter(|project| project.file_name().to_string_lossy().starts_with(&prefix))
        .flat_map(|project| fs::read_dir(project.path()).into_iter().flatten().flatten())
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_stem()?.to_str()?.to_string();
            let is_log = path.extension().is_some_and(|ext| ext == "jsonl");
            // Old versions put the logs of subagents here, as `agent-<id>.jsonl`
            (is_log && is_session_id(&id) && !id.starts_with("agent-")).then_some((id, path))
        })
        .collect()
}

pub fn describe(
    config: &Path,
    trace_file: &Path,
    session_id: &str,
    running: &HashMap<String, Running>,
) -> Option<Description> {
    let projects = config.join("projects");
    let project = trace_file.strip_prefix(&projects).ok()?.components().next()?;
    let file = projects.join(project).join(format!("{session_id}.jsonl"));
    let data = fs::read(file).ok()?;
    let project_name = project.as_os_str().to_str()?;

    let mut info = Description::default();
    let mut prompts = 0;
    let mut first_cwd = None;
    let mut home_cwd = None;
    let (mut custom_title, mut ai_title, mut prompt) = (None, None, None);
    let text = |record: &Value, key: &str| record[key].as_str().map(str::to_string);
    for line in crate::lines(&data) {
        let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
        let is_title =
            has("\"type\":\"custom-title\"") || has("\"type\":\"ai-title\"") || has("\"type\":\"last-prompt\"");
        // Two are enough to tell a conversation from a script
        if prompts < 2 && has("\"type\":\"user\"") && !has("\"tool_result\"") {
            let message = conversation::message(Agent::Claude, line);
            prompts += usize::from(message.is_some_and(|(speaker, _)| speaker == Speaker::Person));
        }
        // 大きいファイルの全行を JSON として読まないよう、欲しい値がある行だけ読む
        let needs_cwd = home_cwd.is_none() && has("\"cwd\":");
        if !is_title && !needs_cwd {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match record["type"].as_str() {
            Some("custom-title") => custom_title = text(&record, "customTitle").or(custom_title),
            Some("ai-title") => ai_title = text(&record, "aiTitle").or(ai_title),
            Some("last-prompt") => prompt = text(&record, "lastPrompt").or(prompt),
            _ => {}
        }
        if let Some(cwd) = record["cwd"].as_str() {
            if project_dir_name(cwd) == project_name {
                home_cwd = Some(PathBuf::from(cwd));
            }
            first_cwd.get_or_insert_with(|| PathBuf::from(cwd));
            info.non_interactive |= record["entrypoint"] == "sdk-cli";
        }
    }
    // Apps such as Beckwell start `claude` the way a script does, but a person goes on talking in them
    info.non_interactive &= prompts < 2;
    info.title = custom_title.or(ai_title).or(prompt);
    info.cwd = home_cwd.or(first_cwd);
    info.last_ms = crate::last_timestamp(&data);
    info.running = running.get(session_id).cloned();
    Some(info)
}

/// The sessions that are open now.
pub fn running(config: &Path) -> HashMap<String, Running> {
    let entries = fs::read_dir(config.join("sessions")).into_iter().flatten();
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| {
            let record: Value = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            let id = record["sessionId"].as_str()?.to_string();
            let pid = record["pid"].as_u64()?;
            let status = record["status"].as_str().map(printable);
            // 再起動の後は同じ pid を別のプロセスが使うので、開始時刻も比べる
            let output = Command::new("ps")
                .env("TZ", "UTC")
                .env("LC_ALL", "C")
                .args(["-o", "lstart=", "-p", &pid.to_string()])
                .output()
                .ok()?;
            let started = String::from_utf8_lossy(&output.stdout);
            (Some(started.trim()) == record["procStart"].as_str()).then_some((id, Running { pid, status }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_dir_name_matches_claude_code() {
        assert_eq!(
            project_dir_name("/Users/me/workspace/kayoiji/.claude/worktrees/textpad-font"),
            "-Users-me-workspace-kayoiji--claude-worktrees-textpad-font"
        );
        assert_eq!(project_dir_name("/a/DEV-174-日本語"), "-a-DEV-174----");
    }

    #[test]
    fn edit_keeps_only_lines_that_changed() {
        // Arrange
        let input = serde_json::json!({
            "old_string": "fn keep() {}\nfn before() {}",
            "new_string": "fn keep() {}\nfn after() {}",
        });

        // Act
        let (added, removed) = edited_lines(&input);

        // Assert
        assert_eq!(added, ["fn after() {}"]);
        assert_eq!(removed, ["fn before() {}"]);
    }
}
