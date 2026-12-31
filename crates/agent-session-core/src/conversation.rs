//! Reads what the person and the agent said to each other, without tool calls and their output.

use std::path::Path;

use memchr::memmem;
use serde_json::Value;

use crate::trace::Agent;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speaker {
    Person,
    Agent,
}

pub fn read(agent: Agent, file: &Path) -> Option<Vec<u8>> {
    match agent {
        Agent::Claude => std::fs::read(file).ok(),
        Agent::Codex => crate::codex::read(file),
    }
}

/// The message in one line of a log.
pub fn message(agent: Agent, line: &[u8]) -> Option<(Speaker, String)> {
    let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
    // Most lines are tool calls, so look before reading the JSON
    let may_match = match agent {
        Agent::Claude => has("\"type\":\"user\"") || has("\"type\":\"assistant\""),
        Agent::Codex => has("\"UserMessage\"") || has("\"AgentMessage\""),
    };
    if !may_match {
        return None;
    }
    let record: Value = serde_json::from_slice(line).ok()?;
    let (speaker, content) = match agent {
        Agent::Claude => claude_content(&record)?,
        Agent::Codex => codex_content(&record)?,
    };
    let text = text_of(content);
    (!text.trim().is_empty()).then_some((speaker, text))
}

fn claude_content(record: &Value) -> Option<(Speaker, &Value)> {
    let speaker = match record["type"].as_str()? {
        "user" => Speaker::Person,
        "assistant" => Speaker::Agent,
        _ => return None,
    };
    // Texts that Claude Code adds by itself are written as if the person had sent them
    let is_added = record["isMeta"] == true
        || record["isCompactSummary"] == true
        || record["origin"]["kind"].as_str().is_some_and(|kind| kind != "human");
    (!is_added).then_some((speaker, &record["message"]["content"]))
}

fn codex_content(record: &Value) -> Option<(Speaker, &Value)> {
    let item = &record["payload"]["item"];
    let speaker = match item["type"].as_str()? {
        "UserMessage" => Speaker::Person,
        "AgentMessage" => Speaker::Agent,
        _ => return None,
    };
    Some((speaker, &item["content"]))
}

fn text_of(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    let parts = content.as_array().into_iter().flatten();
    // The text of a tool result is inside its own `content`, so it is not taken here
    parts
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_of_the_conversation_are_read() {
        let read = |agent, record: Value| message(agent, record.to_string().as_bytes());
        let user = |content: Value| serde_json::json!({"type": "user", "message": {"content": content}});

        assert_eq!(
            read(Agent::Claude, user("hi".into())),
            Some((Speaker::Person, "hi".into()))
        );
        let result = serde_json::json!([{"type": "tool_result", "content": [{"type": "text", "text": "no"}]}]);
        assert_eq!(read(Agent::Claude, user(result)), None);
        let mut added = user("no".into());
        added["origin"] = serde_json::json!({"kind": "task-notification"});
        assert_eq!(read(Agent::Claude, added), None);
        let codex = serde_json::json!({"type": "event_msg", "payload": {"type": "item_completed",
            "item": {"type": "AgentMessage", "content": [{"type": "Text", "text": "done"}]}}});
        assert_eq!(read(Agent::Codex, codex), Some((Speaker::Agent, "done".into())));
    }
}
