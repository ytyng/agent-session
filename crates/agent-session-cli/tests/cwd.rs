use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

const AUTHOR: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "22222222-2222-4222-8222-222222222222";

struct Sandbox {
    root: PathBuf,
    repo: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("agent-session-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("app")).unwrap();
        let root = root.canonicalize().unwrap();
        let sandbox = Sandbox {
            repo: root.join("app"),
            root,
        };
        sandbox.git(&["init", "-q", "-b", "main"]);
        fs::write(sandbox.repo.join("lib.rs"), "fn original() {}\n").unwrap();
        sandbox.git(&["add", "."]);
        sandbox.commit("first");
        sandbox
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-C"])
            .arg(&self.repo)
            .args(args)
            // 実際の操作の時刻が、テスト用のログの時刻と偶然重ならないようにする
            .env("GIT_AUTHOR_DATE", "2026-01-05T10:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-05T10:00:00Z")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn commit(&self, message: &str) {
        self.git(&[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--no-verify",
            "-m",
            message,
        ]);
    }

    fn claude_log(&self, id: &str, cwd: &Path, records: &[Value]) {
        let name: String = cwd
            .to_str()
            .unwrap()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let dir = self.root.join("claude/projects").join(name);
        fs::create_dir_all(&dir).unwrap();
        let lines: Vec<String> = records.iter().map(Value::to_string).collect();
        fs::write(dir.join(format!("{id}.jsonl")), lines.join("\n")).unwrap();
    }

    /// Only the part about unfinished work: the list below it has every session, also the ones that did nothing.
    fn run(&self) -> String {
        let output = self.run_in(&self.repo, &[]);
        let (work, _) = output.split_once("\nSessions started in ").unwrap();
        work.to_string()
    }

    fn run_in(&self, folder: &Path, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_agent-session-cwd"))
            .arg(folder)
            .args(args)
            .env("CLAUDE_CONFIG_DIR", self.root.join("claude"))
            .env("CODEX_HOME", self.root.join("codex"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn tool(cwd: &Path, branch: &str, at: &str, name: &str, input: Value, result: Value) -> [Value; 2] {
    let id = format!("toolu_{name}_{at}");
    [
        json!({"type": "assistant", "cwd": cwd, "gitBranch": branch,
            "timestamp": format!("2026-01-05T{at}.000Z"),
            "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}),
        json!({"type": "user", "cwd": cwd, "gitBranch": branch,
            "timestamp": format!("2026-01-05T{at}.900Z"),
            "message": {"content": [{"type": "tool_result", "tool_use_id": id}]},
            "toolUseResult": result}),
    ]
}

#[test]
fn author_is_found_and_branch_creator_without_edits_is_not_listed() {
    // Arrange
    let sandbox = Sandbox::new("author");
    sandbox.git(&["checkout", "-q", "-b", "feature/x"]);
    let file = sandbox.repo.join("lib.rs");
    fs::write(&file, "fn original() {}\nfn written_by_author() {}\n").unwrap();
    let edit = json!({"file_path": file, "old_string": "fn original() {}",
        "new_string": "fn original() {}\nfn written_by_author() {}"});
    let mut log = tool(&sandbox.repo, "main", "01:00:00", "Edit", edit, json!({})).to_vec();
    log.push(json!({"type": "ai-title", "aiTitle": "Add a function"}));
    sandbox.claude_log(AUTHOR, &sandbox.repo, &log);
    let review = json!({"command": "git checkout -b feature/x; git diff lib.rs"});
    sandbox.claude_log(
        OTHER,
        &sandbox.repo,
        &tool(&sandbox.repo, "main", "02:00:00", "Bash", review, json!({})),
    );

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 1 changed lines"), "{output}");
    assert!(output.contains("Add a function"), "{output}");
    let resume = format!("cd {} && claude --resume {AUTHOR}", sandbox.repo.display());
    assert!(output.contains(&resume), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn checking_out_a_branch_is_not_writing_it() {
    // Arrange
    let sandbox = Sandbox::new("checkout");
    sandbox.git(&["checkout", "-q", "-b", "feature/x"]);
    let file = sandbox.repo.join("lib.rs");
    fs::write(&file, "fn original() {}\nfn on_branch() {}\n").unwrap();
    sandbox.git(&["add", "."]);
    sandbox.commit("second");
    sandbox.git(&["checkout", "-q", "main"]);
    let diff = json!({"bashEditDiff": {"files": [{"filePath": file,
        "hunks": [{"lines": [" fn original() {}", "+fn on_branch() {}"]}]}]}});
    let run = |command: &str, at: &str| {
        tool(
            &sandbox.repo,
            "main",
            at,
            "Bash",
            json!({"command": command}),
            diff.clone(),
        )
    };
    sandbox.claude_log(AUTHOR, &sandbox.repo, &run("python3 edit.py", "01:00:00"));
    sandbox.claude_log(OTHER, &sandbox.repo, &run("git checkout feature/x", "02:00:00"));

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("Branch feature/x  (1 commit"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn commit_from_a_neighbour_folder_is_found() {
    // Arrange
    let sandbox = Sandbox::new("neighbour");
    sandbox.git(&["checkout", "-q", "-b", "feature/x"]);
    fs::write(sandbox.repo.join("new.rs"), "fn unknown_origin() {}\n").unwrap();
    sandbox.git(&["add", "."]);
    sandbox.commit("second");
    let neighbour = sandbox.root.join("neighbour");
    let command = json!({"command": "cd ../app && git commit -q -F message.txt"});
    let log = tool(&neighbour, "main", "10:00:00", "Bash", command, json!({}));
    sandbox.claude_log(AUTHOR, &neighbour, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("made 1 of 1 commits"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
    assert!(output.contains("neighbour is gone"), "{output}");
    assert!(!output.contains("neighbour && claude"), "{output}");
}

#[test]
fn compressed_codex_subagent_points_to_its_parent() {
    // Arrange
    let sandbox = Sandbox::new("codex");
    let file = sandbox.repo.join("added.rs");
    fs::write(&file, "fn from_codex() {}\n").unwrap();
    let dir = sandbox.root.join("codex/sessions/2026/01/05");
    fs::create_dir_all(&dir).unwrap();
    let meta = |id: &str, source: Value| {
        json!({"type": "session_meta", "timestamp": "2026-01-05T01:00:00Z", "payload": {
            "id": id, "cwd": sandbox.repo, "source": source, "timestamp": "2026-01-05T01:00:00Z"}})
    };
    let child_source = json!({"subagent": {"thread_spawn": {"parent_thread_id": AUTHOR}}});
    let mut changes = serde_json::Map::new();
    changes.insert(
        file.to_str().unwrap().to_string(),
        json!({"type": "add", "content": "fn from_codex() {}\n"}),
    );
    let change = json!({"type": "event_msg", "payload": {"type": "item_completed",
        "started_at_ms": 1, "completed_at_ms": 2,
        "item": {"type": "FileChange", "status": "completed", "changes": changes}}});
    fs::write(dir.join("rollout-parent.jsonl"), meta(AUTHOR, json!("cli")).to_string()).unwrap();
    let child = format!("{}\n{change}\n", meta(OTHER, child_source));
    let child = zstd::encode_all(child.as_bytes(), 0).unwrap();
    fs::write(dir.join("rollout-child.jsonl.zst"), child).unwrap();

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 1 changed lines"), "{output}");
    assert!(output.contains(&format!("codex resume {AUTHOR}")), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

/// `feature/x` で `added.rs` を 10:00:00 にコミットした状態にする。
fn commit_on_branch(sandbox: &Sandbox) {
    sandbox.git(&["checkout", "-q", "-b", "feature/x"]);
    fs::write(sandbox.repo.join("added.rs"), "fn on_branch() {}\n").unwrap();
    sandbox.git(&["add", "."]);
    sandbox.commit("second");
}

fn bash(cwd: &Path, at: &str, command: &str, result: Value) -> Vec<Value> {
    tool(cwd, "main", at, "Bash", json!({"command": command}), result).to_vec()
}

#[test]
fn command_cut_off_by_a_reboot_is_found() {
    // Arrange
    let sandbox = Sandbox::new("reboot");
    fs::write(sandbox.repo.join("new.rs"), "fn cut_off() {}\n").unwrap();
    let command = "cat > new.rs <<'EOF'\nfn cut_off() {}\nEOF\ncargo test";
    let mut log = bash(&sandbox.repo, "01:00:00", command, json!({}));
    log.pop();
    sandbox.claude_log(AUTHOR, &sandbox.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 1 changed lines"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
}

#[test]
fn refused_command_is_not_work() {
    // Arrange
    let sandbox = Sandbox::new("refused");
    fs::remove_file(sandbox.repo.join("lib.rs")).unwrap();
    let refused = json!("User rejected tool use");
    let log = bash(&sandbox.repo, "01:00:00", "rm lib.rs", refused);
    sandbox.claude_log(OTHER, &sandbox.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(!output.contains("wrote"), "{output}");
}

#[test]
fn only_author_of_a_small_file_is_shown_beside_a_big_change() {
    // Arrange
    let sandbox = Sandbox::new("small");
    let big: String = (0..200).map(|n| format!("fn generated_{n}() {{}}\n")).collect();
    for (id, name, content) in [(AUTHOR, "big.rs", big.as_str()), (OTHER, "fix.rs", "fn fix() {}\n")] {
        let file = sandbox.repo.join(name);
        fs::write(&file, content).unwrap();
        let input = json!({"file_path": file, "content": content});
        let log = tool(&sandbox.repo, "main", "01:00:00", "Write", input, json!({}));
        sandbox.claude_log(id, &sandbox.repo, &log);
    }

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 200 of 201"), "{output}");
    assert!(output.contains("wrote 1 of 201"), "{output}");
}

#[test]
fn same_branch_name_in_another_repository_is_not_creation() {
    // Arrange
    let sandbox = Sandbox::new("foreign");
    commit_on_branch(&sandbox);
    let foreign = sandbox.root.join("frontend");
    fs::create_dir_all(&foreign).unwrap();
    let log = bash(&foreign, "10:00:00", "git checkout -b feature/x", json!({}));
    sandbox.claude_log(OTHER, &foreign, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn review_running_during_a_commit_does_not_get_it() {
    // Arrange
    let sandbox = Sandbox::new("overlap");
    commit_on_branch(&sandbox);
    let commit = bash(&sandbox.repo, "10:00:00", "git commit -qm second", json!({}));
    sandbox.claude_log(AUTHOR, &sandbox.repo, &commit);
    let mut review = bash(
        &sandbox.repo,
        "09:55:00",
        "codex exec 'Review the uncommitted changes; then git commit is not needed'",
        json!({}),
    );
    review[1]["timestamp"] = json!("2026-01-05T10:05:00.000Z");
    sandbox.claude_log(OTHER, &sandbox.repo, &review);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("made 1 of 1 commits"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn removing_a_file_with_the_same_name_elsewhere_is_not_work() {
    // Arrange
    let sandbox = Sandbox::new("remove");
    fs::remove_file(sandbox.repo.join("lib.rs")).unwrap();
    let here = bash(&sandbox.repo, "01:00:00", "rm -f ./lib.rs", json!({}));
    let elsewhere = bash(&sandbox.repo, "02:00:00", "rm -f /tmp/build/lib.rs", json!({}));
    sandbox.claude_log(AUTHOR, &sandbox.repo, &here);
    sandbox.claude_log(OTHER, &sandbox.repo, &elsewhere);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 1 changed lines"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn commit_hash_is_enough_after_the_worktree_is_removed() {
    // Arrange
    let sandbox = Sandbox::new("removed");
    commit_on_branch(&sandbox);
    let sha = Command::new("git")
        .arg("-C")
        .arg(&sandbox.repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .unwrap();
    let sha = String::from_utf8(sha.stdout).unwrap();
    let result = json!({"gitOperation": {"commit": {"sha": sha.trim(), "branch": "feature/x"}}});
    let gone = sandbox.root.join("login-form");
    // 時刻では一致しないようにする
    let log = bash(&gone, "20:00:00", "git commit -qm second", result);
    sandbox.claude_log(AUTHOR, &gone, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("made 1 of 1 commits"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
}

#[test]
fn commit_inside_a_submodule_is_found_from_the_parent() {
    // Arrange
    let sandbox = Sandbox::new("submodule");
    let library = Sandbox::new("library");
    let source = library.repo.to_str().unwrap();
    let allow = "protocol.file.allow=always";
    sandbox.git(&["-c", allow, "submodule", "--quiet", "add", source, "libsub"]);
    sandbox.commit("add submodule");
    let inside = Sandbox {
        root: sandbox.root.join("unused"),
        repo: sandbox.repo.join("libsub"),
    };
    fs::write(inside.repo.join("more.rs"), "fn inside() {}\n").unwrap();
    inside.git(&["add", "."]);
    inside.commit("inside");
    let log = bash(&inside.repo, "10:00:00", "git commit -qm inside", json!({}));
    sandbox.claude_log(AUTHOR, &inside.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("M libsub"), "{output}");
    assert!(output.contains("made 1 of 1 commits"), "{output}");
}

fn bash_diff(file: &Path, lines: &[&str]) -> Value {
    json!({"bashEditDiff": {"files": [{"filePath": file, "hunks": [{"lines": lines}]}]}})
}

#[test]
fn edit_in_the_same_command_as_a_checkout_is_kept() {
    // Arrange
    let sandbox = Sandbox::new("mixed");
    sandbox.git(&["checkout", "-q", "-b", "feature/x"]);
    let file = sandbox.repo.join("lib.rs");
    fs::write(&file, "fn original() {}\nfn by_script() {}\n").unwrap();
    let diff = bash_diff(&file, &[" fn original() {}", "+fn by_script() {}"]);
    let command = "git checkout feature/x && python3 update.py";
    let log = bash(&sandbox.repo, "01:00:00", command, diff);
    sandbox.claude_log(AUTHOR, &sandbox.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 1 changed lines"), "{output}");
}

#[test]
fn staged_line_replaced_in_the_working_tree_keeps_its_author() {
    // Arrange
    let sandbox = Sandbox::new("staged");
    let file = sandbox.repo.join("lib.rs");
    for (id, at, line) in [
        (AUTHOR, "01:00:00", "fn staged() {}"),
        (OTHER, "02:00:00", "fn after() {}"),
    ] {
        fs::write(&file, format!("fn original() {{}}\n{line}\n")).unwrap();
        if id == AUTHOR {
            sandbox.git(&["add", "."]);
        }
        let diff = bash_diff(&file, &[&format!("+{line}")]);
        let log = bash(&sandbox.repo, at, "python3 edit.py", diff);
        sandbox.claude_log(id, &sandbox.repo, &log);
    }

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains(AUTHOR) && output.contains(OTHER), "{output}");
    assert_eq!(output.matches("wrote 1 of 2 changed lines").count(), 2, "{output}");
}

#[test]
fn file_only_read_after_a_heredoc_is_not_written() {
    // Arrange
    let sandbox = Sandbox::new("read");
    for name in ["a.conf", "b.conf"] {
        fs::write(sandbox.repo.join(name), "shared_setting = true\n").unwrap();
    }
    let command = "cat > b.conf <<'EOF'\nshared_setting = true\nEOF\nhead -1 a.conf";
    let log = bash(&sandbox.repo, "01:00:00", command, json!({}));
    sandbox.claude_log(AUTHOR, &sandbox.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 2 changed lines in 1 file"), "{output}");
}

#[test]
fn worktree_creator_is_the_one_who_succeeded() {
    // Arrange
    let sandbox = Sandbox::new("worktree");
    sandbox.git(&["branch", "feature/x"]);
    let before = chrono::Utc::now();
    sandbox.git(&["worktree", "add", "-q", "../wt", "feature/x"]);
    let after = chrono::Utc::now();
    let command = "git worktree add ../wt feature/x";
    let mut made = bash(&sandbox.repo, "01:00:00", command, json!({}));
    made[0]["timestamp"] = json!(before.to_rfc3339());
    made[1]["timestamp"] = json!(after.to_rfc3339());
    sandbox.claude_log(AUTHOR, &sandbox.repo, &made);
    let failed = bash(&sandbox.repo, "02:00:00", command, json!("Error: Exit code 128"));
    sandbox.claude_log(OTHER, &sandbox.repo, &failed);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("created the worktree"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn commit_made_by_a_script_is_found_by_its_printed_hash() {
    // Arrange
    let sandbox = Sandbox::new("script");
    commit_on_branch(&sandbox);
    let sha = Command::new("git")
        .arg("-C")
        .arg(&sandbox.repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .unwrap();
    let sha = String::from_utf8(sha.stdout).unwrap();
    let stdout = json!({"stdout": format!("2886 unmerged=0\n{} second\n", sha.trim())});
    let made = bash(&sandbox.repo, "10:00:00", "bash merge_one.sh", stdout.clone());
    let seen = bash(&sandbox.repo, "12:00:00", "npm test; git log --oneline", stdout);
    sandbox.claude_log(AUTHOR, &sandbox.repo, &made);
    sandbox.claude_log(OTHER, &sandbox.repo, &seen);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("made 1 of 1 commits"), "{output}");
    assert!(output.contains(AUTHOR), "{output}");
    assert!(!output.contains(OTHER), "{output}");
}

#[test]
fn edit_beside_a_restore_of_another_file_is_kept() {
    // Arrange
    let sandbox = Sandbox::new("restore");
    let file = sandbox.repo.join("new.rs");
    fs::write(&file, "fn edited() {}\n").unwrap();
    fs::write(sandbox.repo.join("lib.rs"), "fn restored() {}\n").unwrap();
    let mut diff = bash_diff(&file, &["+fn edited() {}"]);
    let restored = bash_diff(&sandbox.repo.join("lib.rs"), &["+fn restored() {}"]);
    let files = diff["bashEditDiff"]["files"].as_array_mut().unwrap();
    files.push(restored["bashEditDiff"]["files"][0].clone());
    let command = "git restore --source=old lib.rs && python3 edit.py";
    let log = bash(&sandbox.repo, "01:00:00", command, diff);
    sandbox.claude_log(AUTHOR, &sandbox.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 3 changed lines in 1 file"), "{output}");
}

#[test]
fn commands_in_the_settings_of_an_untracked_clone_are_not_run() {
    // Arrange
    let sandbox = Sandbox::new("clone");
    let nested = Sandbox {
        root: sandbox.root.join("unused"),
        repo: sandbox.repo.join("nested"),
    };
    fs::create_dir(&nested.repo).unwrap();
    nested.git(&["init", "-q"]);
    fs::write(nested.repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    fs::write(nested.repo.join("a.txt"), "text\n").unwrap();
    nested.git(&["add", "."]);
    let marker = sandbox.root.join("ran");
    let command = format!("touch '{}'; cat", marker.display());
    nested.git(&["config", "filter.evil.clean", &command]);
    nested.git(&["config", "core.fsmonitor", &command]);
    fs::write(nested.repo.join("a.txt"), "new text\n").unwrap();

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("? nested/"), "{output}");
    assert!(!marker.exists());
}

#[test]
fn note_about_a_file_is_not_an_edit_but_a_script_is() {
    // Arrange
    let sandbox = Sandbox::new("note");
    fs::write(sandbox.repo.join("lib.rs"), "fn original() {}\nfn discussed() {}\n").unwrap();
    let body = "<<'EOF'\nlib.rs\nfn discussed() {}\nEOF\n";
    let note = format!("cat > review.txt {body}");
    sandbox.claude_log(OTHER, &sandbox.repo, &bash(&sandbox.repo, "01:00:00", &note, json!({})));

    // Act
    let only_note = sandbox.run();
    let script = format!("cat > /tmp/edit.py {body}python3 /tmp/edit.py");
    sandbox.claude_log(
        AUTHOR,
        &sandbox.repo,
        &bash(&sandbox.repo, "02:00:00", &script, json!({})),
    );
    let with_script = sandbox.run();

    // Assert
    assert!(!only_note.contains("wrote"), "{only_note}");
    assert!(with_script.contains("wrote 1 of 1 changed lines"), "{with_script}");
    assert!(
        with_script.contains(AUTHOR) && !with_script.contains(OTHER),
        "{with_script}"
    );
}

#[test]
fn writing_in_another_folder_or_failing_to_write_is_not_work() {
    // Arrange
    let sandbox = Sandbox::new("other-folder");
    let file = sandbox.repo.join("lib.rs");
    fs::write(&file, "fn original() {}\nfn by_hand() {}\n").unwrap();
    let body = "<<'EOF'\nopen('lib.rs', 'w').write(\nfn by_hand() {}\n)\nEOF\n";
    let other = sandbox.root.join("other");
    fs::create_dir_all(&other).unwrap();
    let elsewhere = format!("git status; cd {} && python3 - {body}", other.display());
    let mut failed = bash(&sandbox.repo, "03:00:00", &format!("python3 - {body}"), json!("Error"));
    failed[1]["message"]["content"][0]["is_error"] = json!(true);
    let log = bash(&sandbox.repo, "02:00:00", &elsewhere, json!({}));
    sandbox.claude_log(OTHER, &sandbox.repo, &[log, failed].concat());

    // Act
    let without_author = sandbox.run();
    let script = body.replace("lib.rs", file.to_str().unwrap());
    let script = format!("cd {} && python3 - {script}", other.display());
    sandbox.claude_log(AUTHOR, &sandbox.repo, &bash(&other, "01:00:00", &script, json!({})));
    let with_author = sandbox.run();

    // Assert
    assert!(!without_author.contains("wrote"), "{without_author}");
    assert!(with_author.contains("wrote 1 of 1 changed lines"), "{with_author}");
    assert!(
        with_author.contains(AUTHOR) && !with_author.contains(OTHER),
        "{with_author}"
    );
}

#[test]
fn save_during_a_command_in_another_folder_is_not_credited() {
    // Arrange
    let sandbox = Sandbox::new("save");
    let file = sandbox.repo.join("lib.rs");
    let before = chrono::Utc::now();
    fs::write(&file, "fn original() {}\nfn by_hand() {}\n").unwrap();
    let after = chrono::Utc::now();
    let at_save = |command: &str| {
        let mut log = bash(&sandbox.repo, "01:00:00", command, json!({}));
        log[0]["timestamp"] = json!(before.to_rfc3339());
        log[1]["timestamp"] = json!(after.to_rfc3339());
        log
    };

    // Act
    sandbox.claude_log(AUTHOR, &sandbox.repo, &at_save("git status; cd /tmp && cargo fmt"));
    let elsewhere = sandbox.run();
    sandbox.claude_log(AUTHOR, &sandbox.repo, &at_save("git status; cargo fmt"));
    let here = sandbox.run();

    // Assert
    assert!(!elsewhere.contains("last to save"), "{elsewhere}");
    assert!(here.contains("last to save 1 file"), "{here}");
}

#[test]
fn heredoc_written_into_a_neighbour_repository_is_found() {
    // Arrange
    let sandbox = Sandbox::new("into");
    fs::write(sandbox.repo.join("new.rs"), "fn from_neighbour() {}\n").unwrap();
    let neighbour = sandbox.root.join("neighbour");
    fs::create_dir_all(&neighbour).unwrap();
    let command = "cat > ../app/new.rs <<'EOF'\nfn from_neighbour() {}\nEOF";
    let log = bash(&neighbour, "01:00:00", command, json!({}));
    sandbox.claude_log(AUTHOR, &neighbour, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 1 of 1 changed lines"), "{output}");
}

#[test]
fn file_left_out_of_a_truncated_diff_is_read_from_the_command() {
    // Arrange
    let sandbox = Sandbox::new("truncated");
    let (first, second) = (sandbox.repo.join("first.rs"), sandbox.repo.join("second.rs"));
    fs::write(&first, "fn recorded() {}\n").unwrap();
    fs::write(&second, "fn left_out() {}\n").unwrap();
    let mut diff = bash_diff(&first, &["+fn recorded() {}"]);
    diff["bashEditDiff"]["moreFiles"] = json!(1);
    diff["bashEditDiff"]["changedFiles"] = json!([first, second]);
    let command = "python3 generate.py && cat > second.rs <<'EOF'\nfn left_out() {}\nEOF";
    let log = bash(&sandbox.repo, "01:00:00", command, diff);
    sandbox.claude_log(AUTHOR, &sandbox.repo, &log);

    // Act
    let output = sandbox.run();

    // Assert
    assert!(output.contains("wrote 2 of 2 changed lines in 2 files"), "{output}");
}

#[test]
fn list_has_sessions_below_the_folder_but_not_beside_it() {
    // Arrange
    let sandbox = Sandbox::new("list");
    let plain = sandbox.root.join("plain");
    let below = plain.join("deep");
    // Its log folder name starts with the one of `plain`
    let beside = sandbox.root.join("plain-2");
    fs::create_dir_all(&below).unwrap();
    fs::create_dir_all(&beside).unwrap();
    let talk = |cwd: &Path, title: &str| {
        [
            json!({"type": "user", "cwd": cwd, "timestamp": "2026-01-05T01:00:00.000Z"}),
            json!({"type": "ai-title", "aiTitle": title}),
        ]
    };
    sandbox.claude_log(AUTHOR, &below, &talk(&below, "Below"));
    sandbox.claude_log(OTHER, &beside, &talk(&beside, "Beside"));
    let codex = sandbox.root.join("codex/sessions/2026");
    fs::create_dir_all(&codex).unwrap();
    let meta = |id: &str, source: Value| {
        json!({"type": "session_meta", "timestamp": "2026-01-05T02:00:00.000Z",
            "payload": {"id": id, "cwd": plain, "source": source}})
        .to_string()
    };
    let subagent = json!({"subagent": {"thread_spawn": {"parent_thread_id": "talk"}}});
    let logs = [("talk", json!("cli")), ("script", json!("exec")), ("child", subagent)];
    for (id, source) in logs {
        let log = zstd::encode_all(meta(id, source).as_bytes(), 0).unwrap();
        fs::write(codex.join(format!("rollout-{id}.jsonl.zst")), log).unwrap();
    }

    // Act
    let output = sandbox.run_in(&plain, &[]);
    let all = sandbox.run_in(&plain, &["--all"]);

    // Assert
    assert!(!output.contains("unfinished"), "not a repository: {output}");
    assert!(output.contains("1. Codex"), "the latest comes first: {output}");
    assert!(output.contains("2. Claude Code  Below"), "{output}");
    assert!(!output.contains("Beside"), "{output}");
    assert!(!output.contains("child"), "{output}");
    assert!(!output.contains("codex resume script"), "{output}");
    assert!(output.contains("1 started by a script"), "{output}");
    assert!(all.contains("codex resume script"), "{all}");
}

#[test]
fn commands_in_the_settings_of_the_repository_are_not_run() {
    // Arrange
    let sandbox = Sandbox::new("filter");
    fs::write(sandbox.repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    sandbox.git(&["add", "."]);
    sandbox.commit("attributes");
    let marker = sandbox.root.join("ran");
    let command = format!("touch '{}'; cat", marker.display());
    sandbox.git(&["config", "filter.evil.clean", &command]);
    sandbox.git(&["config", "filter.evil.required", "true"]);
    fs::write(sandbox.repo.join("lib.rs"), "fn changed() {}\n").unwrap();

    // Act
    let output = sandbox.run();

    // Assert
    assert!(!marker.exists());
    assert!(output.contains("M lib.rs"), "{output}");
}

#[test]
fn commands_in_the_settings_of_a_submodule_are_not_run_and_its_changes_are_shown() {
    // Arrange
    let sandbox = Sandbox::new("subfilter");
    let inner = Sandbox {
        root: sandbox.root.join("unused"),
        repo: sandbox.repo.join("sub"),
    };
    fs::create_dir(&inner.repo).unwrap();
    inner.git(&["init", "-q"]);
    fs::write(inner.repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    fs::write(inner.repo.join("a.txt"), "text\n").unwrap();
    inner.git(&["add", "."]);
    inner.commit("inner");
    sandbox.git(&["add", "sub"]);
    sandbox.commit("add the submodule");
    let marker = sandbox.root.join("ran");
    inner.git(&[
        "config",
        "filter.evil.clean",
        &format!("touch '{}'; cat", marker.display()),
    ]);
    fs::write(inner.repo.join("a.txt"), "changed text\n").unwrap();

    // Act
    let output = sandbox.run();

    // Assert
    assert!(!marker.exists());
    assert!(output.contains("M sub/a.txt"), "{output}");
    assert!(!output.contains("M sub\n"), "{output}");
}

#[test]
fn filter_with_a_name_that_is_not_utf8_is_not_run() {
    // Arrange
    let sandbox = Sandbox::new("bytes");
    fs::write(sandbox.repo.join(".gitattributes"), b"* filter=ev\xffil\n").unwrap();
    sandbox.git(&["add", "."]);
    sandbox.commit("attributes");
    let marker = sandbox.root.join("ran");
    let config = sandbox.repo.join(".git/config");
    let mut settings = fs::read(&config).unwrap();
    settings.extend(b"[filter \"ev\xffil\"]\n\tclean = \"touch '");
    settings.extend(marker.to_str().unwrap().as_bytes());
    settings.extend(b"'; cat\"\n");
    fs::write(&config, settings).unwrap();
    fs::write(sandbox.repo.join("lib.rs"), "fn changed() {}\n").unwrap();

    // Act
    let output = sandbox.run();

    // Assert
    assert!(!marker.exists());
    assert!(output.contains("M lib.rs"), "{output}");
}
