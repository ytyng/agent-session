use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{Value, json};

const INVOICE: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "12222222-2222-4222-8222-222222222222";

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let root = std::env::temp_dir().join(format!("agent-session-local-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("claude/projects/-work")).unwrap();
        Home(root)
    }

    fn log(&self, id: &str, title: &str, said: Value) {
        let user = json!({"type": "user", "cwd": "/work", "timestamp": "2026-01-05T01:00:00.000Z",
            "message": {"content": said}});
        let log = format!("{user}\n{}", json!({"type": "ai-title", "aiTitle": title}));
        fs::write(self.0.join(format!("claude/projects/-work/{id}.jsonl")), log).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_agent-session-local"))
            .args(args)
            .env("CLAUDE_CONFIG_DIR", self.0.join("claude"))
            .env("CODEX_HOME", self.0.join("codex"))
            .output()
            .unwrap()
    }

    fn text(&self, args: &[&str]) -> String {
        String::from_utf8(self.run(args).stdout).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_word_has_to_be_in_the_title_or_the_conversation() {
    // Arrange
    let home = Home::new("search");
    home.log(INVOICE, "Invoice", json!("請求書の \"Layout\" を直して"));
    let output = json!([{"type": "tool_result", "content": "layout of a file"}]);
    home.log(OTHER, "Invoice copy", output);

    // Act
    let both = home.text(&["invoice", "layout"]);
    let quoted = home.text(&["\"layout\"", "請求書"]);
    let missing = home.text(&["invoice", "layout", "nowhere"]);

    // Assert
    assert!(both.contains(INVOICE), "{both}");
    assert!(!both.contains(OTHER), "tool output is not the conversation: {both}");
    assert!(both.contains("請求書の \"Layout\" を直して"), "{both}");
    assert!(quoted.contains(INVOICE), "{quoted}");
    assert!(missing.contains("none found"), "{missing}");
}

#[test]
fn switching_needs_the_start_of_exactly_one_id() {
    let home = Home::new("switch");
    home.log(INVOICE, "a", json!("a"));
    home.log(OTHER, "b", json!("b"));

    for (id, reason) in [("1", "more than one session"), ("9", "no session")] {
        let output = home.run(&["--switch", id]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
    }
}

#[test]
fn app_that_starts_claude_like_a_script_is_listed_once_a_person_goes_on() {
    // Arrange
    let home = Home::new("app");
    let said = |text: &str| {
        json!({"type": "user", "cwd": "/work", "entrypoint": "sdk-cli",
            "timestamp": "2026-01-05T01:00:00.000Z", "message": {"content": text}})
    };
    let folder = home.0.join("claude/projects/-work");
    fs::write(
        folder.join(format!("{INVOICE}.jsonl")),
        format!("{}\n{}", said("a"), said("b")),
    )
    .unwrap();
    fs::write(folder.join(format!("{OTHER}.jsonl")), said("a").to_string()).unwrap();

    // Act
    let output = home.text(&[]);

    // Assert
    assert!(output.contains(INVOICE), "{output}");
    assert!(!output.contains(OTHER), "{output}");
    assert!(output.contains("1 started by a script"), "{output}");
}
