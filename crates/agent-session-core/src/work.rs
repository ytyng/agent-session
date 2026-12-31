//! Finds which sessions made the unfinished work in a Git repository.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rayon::prelude::*;
use serde::Serialize;

use crate::evidence::{self, Evidence, Matcher, Target};
use crate::git::{self, Branch, FileChange, Repo, Worktree};
use crate::list::Summary;
use crate::session::{self, Running, Session};
use crate::text::{count, display_path, printable};
use crate::trace::{Agent, LineFilter, Trace};
use crate::{claude, codex, real_path};

pub struct Report<'a> {
    pub repo: &'a Repo,
    pub branches: &'a [Branch],
    pub sessions: &'a [Session],
    pub found: Vec<(&'a Target<'a>, Vec<(usize, Evidence)>)>,
    /// Claude Code は古いログを自動で消すので、見つからない理由の手がかりになる。
    pub oldest_claude_log: Option<i64>,
    claude_dir: &'a Path,
    codex_names: HashMap<String, String>,
    claude_running: HashMap<String, Running>,
    codex_running: HashMap<String, Running>,
}

impl Report<'_> {
    /// None when only the logs of its subagents are left, so that it cannot be resumed.
    pub fn describe(&self, session: &Session) -> Option<Summary> {
        let file = session.main_file();
        let info = match session.agent {
            Agent::Claude => claude::describe(self.claude_dir, file, &session.id, &self.claude_running),
            Agent::Codex => codex::describe(file, self.codex_names.get(&session.id), &self.codex_running),
        }?;
        Some(Summary::new(session.agent, &session.id, file, info))
    }

    /// Branches with nothing of their own that are not checked out anywhere.
    pub fn empty_branches(&self) -> Vec<&str> {
        let checked_out = |name: &String| self.repo.worktrees.iter().any(|w| w.branch.as_ref() == Some(name));
        self.branches
            .iter()
            .filter(|b| b.commits.is_empty() && !checked_out(&b.name))
            .map(|b| b.name.as_str())
            .collect()
    }
}

/// The report borrows from the repository it was made from, so it is handed to `show` instead of returned.
pub fn analyze<R>(path: &Path, show: impl FnOnce(&Report) -> R) -> Result<R> {
    let repo = Repo::open(path)?;
    let branches = repo.branches()?;
    let changes: Vec<Vec<FileChange>> = repo
        .worktrees
        .iter()
        // 消えたフォルダも `git worktree prune` までは一覧に残る
        .map(|w| {
            if w.path.exists() {
                git::uncommitted(&w.path, &repo.worktrees)
            } else {
                Ok(Vec::new())
            }
        })
        .collect::<Result<_>>()?;
    let detached: Vec<Option<Branch>> = repo
        .worktrees
        .iter()
        .map(|worktree| repo.detached(worktree))
        .collect::<Result<_>>()?;
    let targets = targets(&repo, &branches, &detached, &changes);

    let claude_dir = claude::config_dir();
    let codex_dir = codex::home_dir();
    let work = branches.iter().chain(detached.iter().flatten());
    let filter = line_filter(&repo, work, &changes)?;
    let traces = if targets.is_empty() {
        Vec::new()
    } else {
        scan(&claude_dir, &codex_dir, &filter)
    };
    let sessions = session::group(traces);

    let matcher = Matcher::new(&repo);
    let found = targets
        .iter()
        .map(|target| (target, matcher.rank(target, &sessions)))
        .collect();
    Ok(show(&Report {
        repo: &repo,
        branches: &branches,
        sessions: &sessions,
        found,
        oldest_claude_log: claude::log_files(&claude_dir)
            .iter()
            .filter_map(|file| git::millis(fs::metadata(file).ok()?.modified().ok()?))
            .min(),
        codex_names: codex::thread_names(&codex_dir),
        claude_running: claude::running(&claude_dir),
        codex_running: codex::running(),
        claude_dir: &claude_dir,
    }))
}

/// Why a session is shown for a piece of work. `strong` marks the numbers.
pub fn reasons(evidence: &Evidence, strong: impl Fn(String) -> String) -> Vec<String> {
    let mut reasons = Vec::new();
    if evidence.lines > 0 {
        reasons.push(format!(
            "wrote {} of {} changed lines in {}",
            strong(evidence.lines.to_string()),
            evidence.total_lines,
            count(evidence.touched_files, "file")
        ));
    }
    if evidence.plain_files > 0 {
        let files = count(evidence.plain_files, "file");
        reasons.push(format!("edited {} with no comparable text", strong(files)));
    }
    if evidence.saved_files > 0 {
        let files = count(evidence.saved_files, "file");
        reasons.push(format!("last to save {}", strong(files)));
    }
    if evidence.commits > 0 {
        reasons.push(format!(
            "made {} of {} commits",
            strong(evidence.commits.to_string()),
            evidence.total_commits
        ));
    }
    if evidence.created_branch {
        reasons.push("created the branch".to_string());
    }
    if evidence.created_worktree {
        reasons.push("created the worktree".to_string());
    }
    reasons
}

fn targets<'a>(
    repo: &'a Repo,
    branches: &'a [Branch],
    detached: &'a [Option<Branch>],
    changes: &'a [Vec<FileChange>],
) -> Vec<Target<'a>> {
    let mut targets = Vec::new();
    let mut covered: HashSet<&str> = HashSet::new();
    for ((worktree, files), detached) in repo.worktrees.iter().zip(changes).zip(detached) {
        let branch = branches.iter().find(|b| Some(&b.name) == worktree.branch.as_ref());
        if !files.is_empty() {
            targets.push(Target::Changes {
                worktree,
                files,
                branch,
            });
            // commit がまだ無いブランチには、未コミットの変更の他に見せるものが無い
            covered.extend(branch.filter(|b| b.commits.is_empty()).map(|b| b.name.as_str()));
        } else if branch.is_none() && detached.is_none() && !worktree.is_main {
            targets.push(Target::Worktree(worktree));
        }
        if let Some(branch) = detached {
            targets.push(Target::Branch {
                branch,
                worktree: Some(worktree),
            });
        }
    }
    for branch in branches {
        let worktree = repo.worktrees.iter().find(|w| w.branch.as_ref() == Some(&branch.name));
        let unfinished = !branch.commits.is_empty() || worktree.is_some();
        if unfinished && !covered.contains(branch.name.as_str()) {
            targets.push(Target::Branch { branch, worktree });
        }
    }
    targets
}

fn line_filter<'a>(
    repo: &Repo,
    branches: impl Iterator<Item = &'a Branch> + Clone,
    changes: &[Vec<FileChange>],
) -> Result<LineFilter> {
    // README.md のような名前だけで探すと全リポジトリの行が当たるので、親フォルダも付ける。
    // ルート直下のファイルは、リポジトリの名前を含む絶対パスで見つかる
    let files = changes.iter().flatten().chain(branches.clone().flat_map(|b| &b.files));
    let mut needles: HashSet<String> = files
        .filter_map(|file| {
            let (dir, name) = file.rel.trim_end_matches('/').rsplit_once('/')?;
            Some(format!("{}/{name}", evidence::base_name(dir)))
        })
        .collect();
    needles.extend(repo.root.file_name().map(|name| name.to_string_lossy().into_owned()));
    needles.extend(links_into_repo(repo, &[claude::config_dir(), codex::home_dir()]));
    let names = branches.map(|branch| branch.name.clone());
    needles.extend(names.filter(|name| name != git::DETACHED));
    needles.extend(repo.worktrees.iter().flat_map(|w| evidence::path_spellings(&w.path)));
    LineFilter::new(needles.iter().map(String::as_str))
}

/// `~/.claude/CLAUDE.md` のように、設定フォルダから対象リポジトリを指す symlink。
fn links_into_repo(repo: &Repo, dirs: &[PathBuf]) -> Vec<String> {
    let entries = dirs.iter().filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_symlink()))
        .filter(|entry| {
            let real = entry.path().canonicalize().unwrap_or_default();
            repo.worktrees.iter().any(|w| real.starts_with(&w.path))
        })
        .map(|entry| entry.path().to_string_lossy().into_owned())
        .collect()
}

/// 1 つで 200 MB を超えるログがあるので、大きいものから始めて、最後に 1 つだけ残るのを防ぐ。
fn largest_first(mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    files.sort_by_cached_key(|file| Reverse(fs::metadata(file).map_or(0, |meta| meta.len())));
    files
}

fn scan(claude_dir: &Path, codex_dir: &Path, filter: &LineFilter) -> Vec<Trace> {
    let projects = claude_dir.join("projects");
    let claude_files = largest_first(claude::log_files(claude_dir));
    let codex_files = largest_first(codex::log_files(codex_dir));
    let mut traces: Vec<Trace> = claude_files
        .par_iter()
        .with_max_len(1)
        .filter_map(|file| claude::scan(file, &projects, filter))
        .collect();
    traces.par_extend(
        codex_files
            .par_iter()
            .with_max_len(1)
            .filter_map(|file| codex::scan(file, filter)),
    );

    let mut real_paths: HashMap<PathBuf, PathBuf> = HashMap::new();
    for edit in traces.iter_mut().flat_map(|trace| &mut trace.edits) {
        let real = real_paths
            .entry(edit.path.clone())
            .or_insert_with_key(|path| real_path(path));
        edit.path = real.clone();
    }
    traces
}

/// The report with everything resolved to text and numbers, for a window to draw.
#[derive(Serialize)]
pub struct View {
    pub root: String,
    pub default_branch: String,
    pub items: Vec<Item>,
    pub empty_branches: Vec<String>,
}

#[derive(Serialize)]
pub struct Item {
    pub kind: Kind,
    pub branch: Option<String>,
    pub folder: Option<String>,
    pub folder_exists: bool,
    pub upstream_gone: bool,
    pub commits: usize,
    pub files: Vec<File>,
    pub last_change_ms: Option<i64>,
    /// False when the sessions below only had the folder open.
    pub is_known: bool,
    pub sessions: Vec<Author>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Changes,
    Branch,
    Detached,
    Worktree,
}

#[derive(Serialize)]
pub struct File {
    pub status: char,
    pub path: String,
}

#[derive(Serialize)]
pub struct Author {
    pub id: String,
    /// None when its main log is gone, so that it cannot be resumed.
    pub session: Option<Summary>,
    pub reasons: Vec<String>,
    /// Part of the changed lines that it wrote, from 0 to 1.
    pub share: f64,
    pub is_minor: bool,
}

impl View {
    pub fn new(report: &Report) -> View {
        View {
            root: display_path(&report.repo.root),
            default_branch: printable(&report.repo.default_branch),
            items: report
                .found
                .iter()
                .map(|(target, ranked)| item(report, target, ranked))
                .collect(),
            empty_branches: report.empty_branches().into_iter().map(printable).collect(),
        }
    }
}

fn item(report: &Report, target: &Target, ranked: &[(usize, Evidence)]) -> Item {
    let (kind, branch, worktree): (Kind, Option<&Branch>, Option<&Worktree>) = match target {
        Target::Changes { worktree, .. } => (Kind::Changes, None, Some(worktree)),
        Target::Worktree(worktree) => (Kind::Worktree, None, Some(worktree)),
        Target::Branch { branch, worktree } if branch.name == git::DETACHED => {
            (Kind::Detached, Some(branch), *worktree)
        }
        Target::Branch { branch, worktree } => (Kind::Branch, Some(branch), *worktree),
    };
    let files: &[FileChange] = match target {
        Target::Changes { files, .. } => files,
        _ => &[],
    };
    let sessions = ranked.iter().map(|(index, evidence)| {
        let session = &report.sessions[*index];
        Author {
            id: session.id.clone(),
            session: report.describe(session),
            reasons: reasons(evidence, |number| number),
            share: evidence.lines as f64 / evidence.total_lines.max(1) as f64,
            is_minor: evidence.is_minor,
        }
    });
    Item {
        kind,
        branch: branch
            .map(|b| &b.name)
            .or(worktree.and_then(|w| w.branch.as_ref()))
            .filter(|name| *name != git::DETACHED)
            .map(|name| printable(name)),
        folder: worktree.map(|w| display_path(&w.path)),
        folder_exists: worktree.is_none_or(|w| w.path.exists()),
        upstream_gone: branch.is_some_and(|b| b.upstream_gone),
        commits: branch.map_or(0, |b| b.commits.len()),
        files: files
            .iter()
            .map(|file| File {
                status: file.status,
                path: printable(&file.rel),
            })
            .collect(),
        last_change_ms: target.last_change_ms(),
        is_known: ranked.first().is_some_and(|(_, evidence)| evidence.is_strong()),
        sessions: sessions.collect(),
    }
}
