//! Finds sessions by the words in their title, folder and conversation.

use aho_corasick::AhoCorasick;
use rayon::prelude::*;
use serde::Serialize;

use crate::conversation;
use crate::list::Summary;
use crate::text::{one_line, printable};

#[derive(Serialize, Clone, Debug)]
pub struct Hit {
    pub session: Summary,
    /// Where in the conversation the words are. None when only the title or the folder has them.
    pub snippet: Option<String>,
}

/// The sessions that have every word somewhere, in the order given. Case is ignored for ASCII letters.
pub fn search(sessions: &[Summary], query: &str) -> Vec<Hit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_ascii_lowercase).collect();
    if words.is_empty() {
        let all = sessions.iter().cloned();
        return all.map(|session| Hit { session, snippet: None }).collect();
    }
    let Some(finder) = finder(&words) else {
        return Vec::new();
    };
    sessions
        .par_iter()
        .with_max_len(1)
        .filter_map(|session| {
            let snippet = find(session, &words, &finder)?;
            Some(Hit {
                session: session.clone(),
                snippet,
            })
        })
        .collect()
}

/// Finds the words the way they are escaped in a log.
fn finder(words: &[String]) -> Option<AhoCorasick> {
    let escaped = words.iter().map(|word| {
        let json = serde_json::Value::from(word.as_str()).to_string();
        json[1..json.len() - 1].to_string()
    });
    AhoCorasick::builder().ascii_case_insensitive(true).build(escaped).ok()
}

/// None when a word is missing, Some(None) when the title and the folder have them all.
fn find(session: &Summary, words: &[String], finder: &AhoCorasick) -> Option<Option<String>> {
    let title = session.title.as_deref().unwrap_or("");
    let folder = session.folder.as_deref().unwrap_or("");
    let head = format!("{title}\n{folder}\n{}", session.id).to_ascii_lowercase();
    let mut missing: Vec<&String> = words.iter().filter(|word| !head.contains(*word)).collect();
    if missing.is_empty() {
        return Some(None);
    }

    let data = conversation::read(session.agent, &session.file)?;
    let mut snippet = None;
    for line in crate::lines(&data) {
        if !finder.is_match(line) {
            continue;
        }
        let Some((_, text)) = conversation::message(session.agent, line) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        missing.retain(|word| match lower.find(*word) {
            Some(at) => {
                snippet.get_or_insert_with(|| around(&text, at));
                false
            }
            None => true,
        });
        if missing.is_empty() {
            return Some(snippet);
        }
    }
    None
}

/// `to_ascii_lowercase` keeps the length, so a position in the lower case text is one in `text` too.
fn around(text: &str, at: usize) -> String {
    const BEFORE: usize = 40;
    const LENGTH: usize = 160;
    let skipped = text[..at].chars().count().saturating_sub(BEFORE);
    let part: String = text.chars().skip(skipped).take(LENGTH).collect();
    let is_cut = text.chars().count() > skipped + LENGTH;
    let dots = |cut: bool| if cut { "…" } else { "" };
    printable(&format!(
        "{}{}{}",
        dots(skipped > 0),
        one_line(&part, LENGTH),
        dots(is_cut)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_is_cut_around_the_word_without_breaking_characters() {
        let text = format!("{}鍵\nの話{}", "あ".repeat(100), "い".repeat(300));
        let at = text.find('鍵').unwrap();

        let snippet = around(&text, at);

        assert!(snippet.starts_with("…あ") && snippet.ends_with("い…"), "{snippet}");
        assert!(snippet.contains("鍵 の話"), "{snippet}");
    }
}
