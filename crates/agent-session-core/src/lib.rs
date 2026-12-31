//! Reads the logs of Claude Code and Codex, without a user interface.
//! The command line tools and the desktop app are thin layers on top of this.

pub mod ask;
pub mod claude;
pub mod codex;
pub mod conversation;
pub mod evidence;
pub mod git;
pub mod list;
pub mod search;
pub mod session;
mod shell;
pub mod switch;
pub mod text;
pub mod trace;
pub mod work;

use std::fs;
use std::path::{Path, PathBuf};

pub use anyhow::Error;
use memchr::memmem;

/// `~/.claude/skills` のような symlink を通した編集を、実体のパスにそろえる。
/// 消えたファイルのパスも、残っている親までは symlink を解く。
pub fn real_path(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|dir| {
            let real = dir.canonicalize().ok()?;
            let rest = path.strip_prefix(dir).ok()?;
            // 空のパスを join すると、末尾に / が付く
            Some(if rest.as_os_str().is_empty() {
                real
            } else {
                real.join(rest)
            })
        })
        .unwrap_or_else(|| path.to_path_buf())
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_files(&entry.path(), files),
            Ok(kind) if kind.is_file() => files.push(entry.path()),
            _ => {}
        }
    }
}

fn lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut start = 0;
    memchr::memchr_iter(b'\n', data)
        .chain(std::iter::once(data.len()))
        .map(move |end| {
            let line = &data[start..end];
            start = end + 1;
            line
        })
        .filter(|line| !line.is_empty())
}

fn last_timestamp(data: &[u8]) -> Option<i64> {
    const KEY: &[u8] = b"\"timestamp\":\"";
    let at = memmem::rfind(data, KEY)? + KEY.len();
    let end = at + memchr::memchr(b'"', &data[at..])?;
    trace::parse_time(std::str::from_utf8(&data[at..end]).ok()?)
}
