//! Turning values from the logs into text that is safe to show or to paste into a shell.

use std::path::Path;

pub fn count(number: usize, noun: &str) -> String {
    format!("{number} {noun}{}", if number == 1 { "" } else { "s" })
}

pub fn display_path(path: &Path) -> String {
    match path.strip_prefix(crate::home()) {
        Ok(rel) if !rel.as_os_str().is_empty() => printable(&format!("~/{}", rel.display())),
        _ => printable(&path.to_string_lossy()),
    }
}

pub fn shell_quote(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+@%:,".contains(c);
    if text.chars().all(plain) {
        return text.to_string();
    }
    if text.contains(char::is_control) {
        let escape = |c: char| match c {
            '\'' | '\\' => format!("\\{c}"),
            c if c.is_control() => format!("\\x{:02x}", c as u32),
            c => c.to_string(),
        };
        return format!("$'{}'", text.chars().map(escape).collect::<String>());
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// ログやファイル名にエスケープシーケンスがあると、端末の表示が崩れる。
pub fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// The text as one line of at most `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    printable(&words.join(" ")).chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_quoted_only_when_needed() {
        assert_eq!(shell_quote("/a/b-c.d"), "/a/b-c.d");
        assert_eq!(shell_quote("/a/it's here"), r"'/a/it'\''s here'");
        assert_eq!(shell_quote("/a/\u{1b}[31m'x"), r"$'/a/\x1b[31m\'x'");
    }
}
