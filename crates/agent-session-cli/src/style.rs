// Each tool uses only some of the colors
#![allow(dead_code)]

use std::io::IsTerminal;
use std::sync::LazyLock;

pub const BOLD: &str = "1";
pub const DIM: &str = "2";
pub const RED: &str = "31";
pub const GREEN: &str = "32";
pub const YELLOW: &str = "33";
pub const BLUE: &str = "34";
pub const MAGENTA: &str = "35";
pub const CYAN: &str = "36";
pub const GRAY: &str = "90";
pub const STRONG: &str = "1;32";
pub const COMMAND: &str = "1;36";
pub const ALERT: &str = "1;30;43";
pub const CLAUDE: &str = "1;38;5;173";
pub const CODEX: &str = "1;38;5;75";

static ENABLED: LazyLock<bool> = LazyLock::new(|| {
    let is_set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if is_set("NO_COLOR") {
        return false;
    }
    // `agent-session | less -R` のように、パイプの先で色を使う時のため
    if is_set("CLICOLOR_FORCE") {
        return true;
    }
    std::io::stdout().is_terminal() && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
});

pub fn enabled() -> bool {
    *ENABLED
}

pub fn paint(style: &str, text: &str) -> String {
    if enabled() && !text.is_empty() {
        format!("\x1b[{style}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}
