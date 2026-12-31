use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aho_corasick::{AhoCorasick, packed};
use anyhow::Result;

use crate::git::significant_lines;
use crate::shell::Step;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Codex,
}

#[derive(Default)]
pub struct Edit {
    pub path: PathBuf,
    pub start_ms: i64,
    pub end_ms: i64,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub deleted: bool,
    pub source: Source,
}

/// 編集の記録の確かさ。後ろのものほど確か。
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Source {
    /// ブランチの切り替えなどと同じコマンドの差分。既にあった内容が混ざっている。
    Mixed,
    /// 差分の記録ではなく、コマンドの文字列から読み取った。
    Command,
    #[default]
    Recorded,
}

pub struct ShellCommand {
    pub text: String,
    pub steps: Vec<Step>,
    pub start_ms: i64,
    pub end_ms: i64,
    /// このコマンドが作ったと分かっているコミットのハッシュ (短縮形)。
    pub commit_shas: Vec<String>,
    /// 出力に出てきたハッシュ。スクリプトの中のコミットを、時刻と合わせて見つける。
    pub shown_shas: Vec<String>,
    pub failed: bool,
    /// 変えた全部のファイルの行の記録がログにある。ある時は、コマンドの文字列から推測しない。
    pub has_diff: bool,
}

impl ShellCommand {
    pub fn is_read_only(&self) -> bool {
        self.steps.iter().all(Step::is_read_only)
    }

    /// 失敗した部分が分かるのは、コマンドが 1 つだけの時に限る。
    /// `git commit && git push` の失敗では、commit は成功しているかもしれない。
    pub fn failed_alone(&self) -> bool {
        self.failed && self.steps.len() == 1
    }

    /// 消したファイルと書いたファイル。差分の記録が無いログでは、コマンドの文字列にだけ残る。
    pub fn inferred_edits(&self) -> Vec<Edit> {
        if self.failed || self.has_diff {
            return Vec::new();
        }
        let edit = |path: PathBuf, deleted: bool| Edit {
            path,
            start_ms: self.start_ms,
            end_ms: self.end_ms,
            deleted,
            source: Source::Command,
            ..Default::default()
        };
        let removed = self.steps.iter().flat_map(Step::removed_paths);
        let written = self.steps.iter().flat_map(Step::written_paths);
        removed
            .map(|path| edit(path, true))
            .chain(written.map(|path| edit(path, false)))
            .collect()
    }
}

#[derive(Default)]
pub struct Visit {
    pub count: u32,
    pub first_ms: i64,
    pub last_ms: i64,
}

/// 1 つのログファイルから取り出した、対象リポジトリに関係する出来事。
pub struct Trace {
    pub agent: Agent,
    pub session_id: String,
    pub parent_id: Option<String>,
    pub file: PathBuf,
    /// サブエージェントのログは resume できないので、題名や cwd を取る元にしない。
    pub is_subagent: bool,
    pub edits: Vec<Edit>,
    pub commands: Vec<ShellCommand>,
    /// (cwd, branch) ごとの活動
    pub visits: HashMap<(String, String), Visit>,
    /// エージェントの機能 (EnterWorktree) で作った worktree のパス
    pub entered_worktrees: Vec<PathBuf>,
}

impl Trace {
    pub fn new(agent: Agent, session_id: String, file: &Path) -> Trace {
        Trace {
            agent,
            session_id,
            parent_id: None,
            file: file.to_path_buf(),
            is_subagent: false,
            edits: Vec::new(),
            commands: Vec::new(),
            visits: HashMap::new(),
            entered_worktrees: Vec::new(),
        }
    }

    pub fn visit(&mut self, cwd: &str, branch: &str, at_ms: i64) {
        let key = (cwd.to_string(), branch.to_string());
        let visit = self.visits.entry(key).or_default();
        visit.first_ms = if visit.count == 0 {
            at_ms
        } else {
            visit.first_ms.min(at_ms)
        };
        visit.count += 1;
        visit.last_ms = visit.last_ms.max(at_ms);
    }
}

/// ログは数 GB あるので、JSON として読む前に、対象に関係する語を含む行だけに絞る。
pub struct LineFilter {
    needles: AhoCorasick,
    /// SIMD で数倍速いが、語が多いと作れない。
    packed: Option<packed::Searcher>,
}

impl LineFilter {
    pub fn new<'a>(needles: impl Iterator<Item = &'a str>) -> Result<LineFilter> {
        // ログの中の文字列は JSON としてエスケープされている
        let escaped: Vec<String> = needles
            .map(|needle| {
                let json = serde_json::Value::from(needle).to_string();
                json[1..json.len() - 1].to_string()
            })
            .collect();
        Ok(LineFilter {
            packed: packed::Searcher::new(&escaped),
            needles: AhoCorasick::new(&escaped)?,
        })
    }

    /// 対象の語を含む行と、その行の始まりの位置。
    pub fn matching_lines<'d>(&self, data: &'d [u8]) -> impl Iterator<Item = (usize, &'d [u8])> {
        let mut from = 0;
        std::iter::from_fn(move || {
            let rest = data.get(from..)?;
            let hit = match &self.packed {
                Some(packed) => packed.find(rest)?.start(),
                None => self.needles.find(rest)?.start(),
            };
            let start = memchr::memrchr(b'\n', &rest[..hit]).map_or(0, |at| at + 1);
            let end = memchr::memchr(b'\n', &rest[hit..]).map_or(rest.len(), |at| hit + at);
            let line = (from + start, &rest[start..end]);
            from += end + 1;
            Some(line)
        })
    }
}

pub fn lines_of(text: &str) -> Vec<String> {
    significant_lines(text).collect()
}

/// `+` `-` ` ` で始まる diff の本文を、足した行と消した行に分ける。
pub fn split_diff<'a>(lines: impl Iterator<Item = &'a str>) -> (Vec<String>, Vec<String>) {
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for line in lines {
        if let Some(text) = line.strip_prefix('+') {
            added.extend(significant_lines(text));
        } else if let Some(text) = line.strip_prefix('-') {
            removed.extend(significant_lines(text));
        }
    }
    (added, removed)
}

/// `git commit` の出力の `[branch 1a2b3c4] subject` にあるハッシュ。
pub fn commit_shas(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let (head, _) = line.strip_prefix('[')?.split_once(']')?;
            let sha = head.rsplit(' ').next()?;
            let is_sha = sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit());
            (head.contains(' ') && is_sha).then(|| sha.to_string())
        })
        .collect()
}

/// `git log --oneline` のように、行の先頭にあるハッシュ。
pub fn shown_shas(output: &str) -> Vec<String> {
    let first_words = output.lines().filter_map(|line| line.split_whitespace().next());
    first_words
        .filter(|word| (7..=40).contains(&word.len()))
        .filter(|word| word.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .collect()
}

/// resume のコマンドに入れて安全な ID か。`-` で始まると、オプションとして読まれる。
pub fn is_session_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn parse_time(text: &str) -> Option<i64> {
    Some(chrono::DateTime::parse_from_rfc3339(text).ok()?.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_hash_is_read_from_git_output() {
        let output = "[INFO] build\n[feature/x 1a2b3c4] add [x]\n[main (root-commit) deadbeef] a\n";
        assert_eq!(commit_shas(output), ["1a2b3c4", "deadbeef"]);
    }

    #[test]
    fn only_first_words_that_look_like_hashes_are_shown_hashes() {
        let output = "1a2b3c4 Merge branch\n2886 unmerged=0\nsee deadbeef\n  cafebabe1 x\n";
        assert_eq!(shown_shas(output), ["1a2b3c4", "cafebabe1"]);
    }

    #[test]
    fn session_id_cannot_become_an_option() {
        assert!(is_session_id("01a252f9-2281-7332-8b48-86b22ffd5c2e"));
        assert!(!is_session_id("--yolo"));
        assert!(!is_session_id("a; b"));
        assert!(!is_session_id(""));
    }

    #[test]
    fn each_matching_line_is_returned_once_with_its_offset() {
        // Arrange
        let data = b"needle needle\nother\n\nx needle\nneedle";
        let few = LineFilter::new(["needle"].into_iter()).unwrap();
        let names: Vec<String> = (0..500).map(|n| format!("name{n}")).collect();
        let many = LineFilter::new(names.iter().map(String::as_str).chain(["needle"])).unwrap();

        for filter in [few, many] {
            // Act
            let lines: Vec<_> = filter.matching_lines(data).collect();

            // Assert
            let expected: [(usize, &[u8]); 3] = [(0, b"needle needle"), (21, b"x needle"), (30, b"needle")];
            assert_eq!(lines, expected);
        }
    }
}
