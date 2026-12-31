use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};

const MAX_UNTRACKED_BYTES: u64 = 2 * 1024 * 1024;
/// detached HEAD の時のブランチ名。Claude Code のログでもこの名前になる。
pub const DETACHED: &str = "HEAD";

pub struct Worktree {
    pub path: PathBuf,
    /// None の時は detached HEAD。
    pub branch: Option<String>,
    pub is_main: bool,
    pub created_ms: Option<i64>,
}

#[derive(Default)]
pub struct FileChange {
    pub rel: String,
    pub status: char,
    /// 親が登録している submodule。
    pub is_submodule: bool,
    pub added: HashSet<String>,
    pub removed: HashSet<String>,
    pub mtime_ms: Option<i64>,
    /// 行で照合できないファイルだけに入れる、最後にコミットされた時刻。
    pub committed_s: Option<i64>,
    /// submodule の、親にまだ記録されていないコミット。
    pub commits: Vec<Commit>,
}

impl FileChange {
    pub fn has_no_lines(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.commits.is_empty()
    }
}

pub struct Commit {
    pub sha: String,
    pub author_s: i64,
    pub committer_s: i64,
}

pub struct Branch {
    pub name: String,
    pub commits: Vec<Commit>,
    pub files: Vec<FileChange>,
    pub created_s: Option<i64>,
    pub upstream_gone: bool,
}

pub struct Repo {
    pub root: PathBuf,
    pub default_branch: String,
    pub worktrees: Vec<Worktree>,
    pub origin: Option<String>,
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_with_config(dir, args, &[])
}

/// `config` replaces settings of the repository for this one call.
fn git_with_config(dir: &Path, args: &[&str], config: &[(OsString, &str)]) -> Result<String> {
    let output = run(dir, args, config)?;
    if !output.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run(dir: &Path, args: &[&str], config: &[(OsString, &str)]) -> Result<Output> {
    let mut command = Command::new("git");
    // Through the environment, because a name with `=` in it cannot be given with `-c`
    command.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (index, (name, value)) in config.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), name)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        // The error text is compared in `is_repository`
        .env("LC_ALL", "C")
        // 調べるだけのツールなので、リポジトリの設定に書かれたコマンドを動かさない
        .args(["-c", "core.quotePath=false", "-c", "core.fsmonitor=false"])
        // Would run the program in gpg.program
        .args(["-c", "log.showSignature=false", "-C"])
        .arg(dir)
        .args(args)
        .output()
        .context("failed to run git")
}

/// False outside a repository. Other failures (no `git`, a folder owned by someone else) stay errors.
pub fn is_repository(dir: &Path) -> Result<bool> {
    match git(dir, &["rev-parse", "--git-dir"]) {
        Ok(_) => Ok(true),
        Err(error) if error.to_string().contains("not a git repository") => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn origin_url(dir: &Path) -> Option<String> {
    git(dir, &["config", "--get", "remote.origin.url"])
        .ok()
        .map(|url| url.trim().to_string())
}

impl Repo {
    pub fn open(path: &Path) -> Result<Repo> {
        let listing = git(path, &["worktree", "list", "--porcelain", "-z"])?;
        let mut worktrees = parse_worktrees(&listing);
        // submodule では、先頭が作業ツリーではなく `.git/modules/<name>` になる
        if let Some(main) = worktrees.first_mut()
            && let Ok(top) = git(&main.path, &["rev-parse", "--show-toplevel"])
        {
            main.path = PathBuf::from(top.trim_end_matches('\n'));
        }
        let root = worktrees.first().context("no worktree found")?.path.clone();
        Ok(Repo {
            default_branch: default_branch(&root, worktrees[0].branch.as_deref()),
            origin: origin_url(&root),
            root,
            worktrees,
        })
    }

    fn default_refs(&self) -> Vec<String> {
        [
            format!("refs/heads/{}", self.default_branch),
            format!("refs/remotes/origin/{}", self.default_branch),
        ]
        .into_iter()
        .filter(|name| git(&self.root, &["rev-parse", "--verify", "-q", name]).is_ok())
        .collect()
    }

    pub fn branches(&self) -> Result<Vec<Branch>> {
        let defaults = self.default_refs();
        let listing = git(
            &self.root,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:lstrip=2)%09%(upstream:track)",
                "refs/heads",
            ],
        )?;
        listing
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter(|(name, _)| *name != self.default_branch)
            .map(|(name, track)| self.branch(name, track == "[gone]", &defaults))
            .collect()
    }

    /// どのブランチにも入っていない、detached HEAD のコミット。
    pub fn detached(&self, worktree: &Worktree) -> Result<Option<Branch>> {
        if worktree.branch.is_some() || !worktree.path.exists() {
            return Ok(None);
        }
        let Ok(head) = git(&worktree.path, &["rev-parse", "--verify", "-q", "HEAD"]) else {
            return Ok(None);
        };
        let others = ["--branches".to_string(), "--remotes".to_string()];
        let branch = self.work(DETACHED, head.trim(), &others, &self.default_refs())?;
        Ok((!branch.commits.is_empty()).then_some(branch))
    }

    fn branch(&self, name: &str, upstream_gone: bool, defaults: &[String]) -> Result<Branch> {
        let full = format!("refs/heads/{name}");
        Ok(Branch {
            created_s: self.branch_created(&full),
            upstream_gone,
            ..self.work(name, &full, defaults, defaults)?
        })
    }

    fn work(&self, name: &str, full: &str, known: &[String], defaults: &[String]) -> Result<Branch> {
        let mut args = vec!["log", "--format=%H %at %ct", full, "--not"];
        args.extend(known.iter().map(String::as_str));
        let commits = parse_commits(&git(&self.root, &args)?);

        let files = if commits.is_empty() {
            Vec::new()
        } else {
            let mut args = vec!["merge-base", full];
            args.extend(defaults.iter().map(String::as_str));
            // 履歴を共有しないブランチには merge-base が無く、git は失敗を返す
            let base = match git(&self.root, &args) {
                Ok(base) if !defaults.is_empty() => base.trim().to_string(),
                _ => empty_tree(&self.root)?,
            };
            parse_patch(&diff(&self.root, &[&base, full])?)
        };

        Ok(Branch {
            name: name.to_string(),
            commits,
            files,
            created_s: None,
            upstream_gone: false,
        })
    }

    fn branch_created(&self, full: &str) -> Option<i64> {
        let log = git(
            &self.root,
            &["reflog", "show", "--date=unix", "--format=%gd%x09%gs", full],
        )
        .ok()?;
        let (selector, subject) = log.lines().last()?.split_once('\t')?;
        // 古い reflog は期限切れで消えるため、残った最古の行が作成時とは限らない
        if !subject.starts_with("branch: Created") {
            return None;
        }
        selector.rsplit_once("@{")?.1.trim_end_matches('}').parse().ok()
    }
}

fn default_branch(root: &Path, current: Option<&str>) -> String {
    if let Ok(head) = git(root, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        return head.trim().trim_start_matches("origin/").to_string();
    }
    let local = git(
        root,
        &[
            "for-each-ref",
            "--sort=committerdate",
            "--format=%(refname:lstrip=2)",
            "refs/heads",
        ],
    )
    .unwrap_or_default();
    let local: Vec<&str> = local.lines().collect();
    // どちらも無ければ最も古いブランチを選ぶ。今のブランチを選ぶと、作業中のブランチが対象から消える
    ["main", "master"]
        .into_iter()
        .find(|name| local.contains(name))
        .or(local.iter().copied().find(|name| Some(*name) != current))
        .or(current)
        .unwrap_or("main")
        .to_string()
}

/// リポジトリのハッシュの方式 (SHA-1 / SHA-256) に合った、空のツリーの ID。
fn empty_tree(dir: &Path) -> Result<String> {
    Ok(git(dir, &["hash-object", "-t", "tree", "/dev/null"])?
        .trim()
        .to_string())
}

fn parse_commits(log: &str) -> Vec<Commit> {
    log.lines().filter_map(parse_commit).collect()
}

fn parse_commit(line: &str) -> Option<Commit> {
    let mut parts = line.split(' ');
    Some(Commit {
        sha: parts.next()?.to_string(),
        author_s: parts.next()?.parse().ok()?,
        committer_s: parts.next()?.parse().ok()?,
    })
}

fn parse_worktrees(listing: &str) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    for block in listing.split("\0\0") {
        let Some(path) = block.split('\0').find_map(|l| l.strip_prefix("worktree ")) else {
            continue;
        };
        if block.split('\0').any(|l| l == "bare") {
            continue;
        }
        let path = PathBuf::from(path);
        let branch = block
            .split('\0')
            .find_map(|l| l.strip_prefix("branch refs/heads/"))
            .map(str::to_string);
        // linked worktree の .git はファイルで、作成後に書き換わらない
        let created_ms = fs::metadata(path.join(".git"))
            .ok()
            .filter(|meta| meta.is_file())
            .and_then(|meta| millis(meta.modified().ok()?));
        worktrees.push(Worktree {
            is_main: worktrees.is_empty(),
            path,
            branch,
            created_ms,
        });
    }
    worktrees
}

pub fn millis(time: std::time::SystemTime) -> Option<i64> {
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

fn diff(dir: &Path, revisions: &[&str]) -> Result<String> {
    let mut args = vec![
        "diff",
        // 変わっていない行も読み、元からある行を書いた証拠に数えないようにする
        "--unified=1000000",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        // With `none`, Git reads the working tree of a submodule with the filters in the settings of that submodule.
        // `uncommitted` goes into each submodule itself
        "--ignore-submodules=dirty",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    args.extend(revisions);
    args.push("--");
    git_with_config(dir, &args, &repository_filters(dir)?)
}

/// Turns off the filters that the repository itself defines: a diff of the working tree runs their commands.
/// Filters in the user's own settings, such as Git LFS, stay on.
fn repository_filters(dir: &Path) -> Result<Vec<(OsString, &'static str)>> {
    const NOTHING_FOUND: i32 = 1;
    let args = [
        "config",
        "--includes",
        "--show-scope",
        "--name-only",
        "-z",
        "--get-regexp",
        r"^filter\.",
    ];
    let output = run(dir, &args, &[])?;
    // Without the list, the diff could run a filter
    if !output.status.success() && output.status.code() != Some(NOTHING_FOUND) {
        bail!(
            "cannot read the filters: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    // As bytes: a name that is not UTF-8 has to be replaced under exactly that name
    let fields: Vec<&[u8]> = output.stdout.split(|byte| *byte == 0).collect();
    let of_repository = fields
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|pair| matches!(pair[0], b"local" | b"worktree"));
    let drivers: HashSet<Vec<u8>> = of_repository
        .filter_map(|pair| Some(pair[1][..memchr::memrchr(b'.', pair[1])?].to_vec()))
        .collect();
    let settings = drivers.into_iter().flat_map(|driver| {
        [(".clean", ""), (".process", ""), (".required", "false")].map(|(key, value)| {
            let name = [driver.as_slice(), key.as_bytes()].concat();
            (OsString::from_vec(name), value)
        })
    });
    Ok(settings.collect())
}

/// The folders of all submodules in the index.
fn submodules(worktree: &Path) -> Result<Vec<String>> {
    let listing = git(worktree, &["ls-files", "--stage", "-z"])?;
    let entries = listing.split('\0').filter(|entry| entry.starts_with("160000 "));
    Ok(entries
        .filter_map(|entry| Some(entry.split_once('\t')?.1.to_string()))
        .collect())
}

/// worktree の未コミットの変更。submodule の中の変更は `sub/path` の形で含める。
/// `worktrees` は、中に入れ子で置かれていても別に調べるので除く。
pub fn uncommitted(worktree: &Path, worktrees: &[Worktree]) -> Result<Vec<FileChange>> {
    let has_head = git(worktree, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
    let base = if has_head {
        "HEAD".to_string()
    } else {
        empty_tree(worktree)?
    };
    let mut files = parse_patch(&diff(worktree, &[&base])?);

    // ステージした後に作業ツリーで書き換えた行は、HEAD との差分に出ない
    for staged in parse_patch(&diff(worktree, &["--cached", &base])?) {
        match files.iter_mut().find(|file| file.rel == staged.rel) {
            Some(file) => {
                file.added.extend(staged.added);
                file.removed.extend(staged.removed);
            }
            None => files.push(staged),
        }
    }

    let untracked = git(worktree, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for rel in untracked.split('\0').filter(|rel| !rel.is_empty()) {
        let path = worktree.join(rel);
        if worktrees.iter().any(|other| path == other.path) {
            continue;
        }
        files.push(FileChange {
            rel: rel.to_string(),
            status: '?',
            added: read_lines(&path),
            ..Default::default()
        });
    }
    let mut files = merge_same_path(files);
    // The diff has only the submodules with another commit, not the ones with uncommitted changes
    for rel in submodules(worktree)? {
        if worktree.join(&rel).join(".git").exists() && !files.iter().any(|file| file.rel == rel) {
            files.push(FileChange {
                rel,
                status: 'M',
                is_submodule: true,
                ..Default::default()
            });
        }
    }

    let mut result = Vec::new();
    for mut file in files {
        let path = worktree.join(&file.rel);
        // 未追跡の clone には入らない。その clone の設定にある filter などのコマンドが動くため
        if file.is_submodule && path.join(".git").exists() {
            let inner = uncommitted(&path, worktrees)?;
            let is_clean = inner.is_empty();
            let prefix = file.rel.trim_end_matches('/').to_string();
            result.extend(inner.into_iter().map(|mut child| {
                child.rel = format!("{prefix}/{}", child.rel);
                child
            }));
            file.commits = submodule_commits(&path, &file);
            if file.commits.is_empty() && (!is_clean || file.has_no_lines()) {
                continue;
            }
            file.added.clear();
            file.removed.clear();
        }
        if file.has_no_lines() && file.status != '?' {
            let log = git(worktree, &["log", "-1", "--format=%ct", "--", &file.rel]);
            file.committed_s = log.ok().and_then(|time| time.trim().parse().ok());
        }
        file.mtime_ms = fs::symlink_metadata(&path)
            .ok()
            .filter(|meta| !meta.is_dir())
            .and_then(|meta| millis(meta.modified().ok()?));
        result.push(file);
    }
    Ok(result)
}

/// 親の差分の `Subproject commit <sha>` の、古い方から新しい方までのコミット。
fn submodule_commits(submodule: &Path, file: &FileChange) -> Vec<Commit> {
    let sha = |lines: &HashSet<String>| {
        let mut lines = lines.iter();
        lines.find_map(|line| {
            let sha = line.strip_prefix("Subproject commit ")?.trim_end_matches("-dirty");
            is_object_id(sha).then(|| sha.to_string())
        })
    };
    let (Some(old), Some(new)) = (sha(&file.removed), sha(&file.added)) else {
        return Vec::new();
    };
    let log = git(submodule, &["log", "--format=%H %at %ct", &new, "--not", &old]);
    log.map_or_else(|_| Vec::new(), |log| parse_commits(&log))
}

/// The text of a diff can be anything, also something that Git would read as an option.
fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_lines(path: &Path) -> HashSet<String> {
    let readable = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_UNTRACKED_BYTES);
    if !readable {
        return HashSet::new();
    }
    match fs::read(path) {
        Ok(bytes) if !bytes.contains(&0) => significant_lines(&String::from_utf8_lossy(&bytes)).collect(),
        _ => HashSet::new(),
    }
}

/// `}` や空行のように、どのファイルにもある行は誰が書いたかの証拠にならないため捨てる。
pub fn significant_lines(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines()
        .map(str::trim)
        .filter(|line| line.chars().filter(|c| c.is_alphanumeric()).count() >= 4)
        .map(str::to_string)
}

/// 消してから作り直したファイルや、symlink から変わったファイルは、同じパスが 2 回出る。
fn merge_same_path(files: Vec<FileChange>) -> Vec<FileChange> {
    let mut merged: Vec<FileChange> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for file in files {
        match positions.get(&file.rel) {
            Some(&at) => {
                let first = &mut merged[at];
                first.status = 'M';
                first.added.extend(file.added);
                first.removed.extend(file.removed);
                drop_lines_on_both_sides(first);
            }
            None => {
                positions.insert(file.rel.clone(), merged.len());
                merged.push(file);
            }
        }
    }
    merged
}

fn drop_lines_on_both_sides(file: &mut FileChange) {
    let both: Vec<String> = file.added.intersection(&file.removed).cloned().collect();
    for line in both {
        file.added.remove(&line);
        file.removed.remove(&line);
    }
}

fn parse_patch(patch: &str) -> Vec<FileChange> {
    let mut files: Vec<FileChange> = Vec::new();
    let mut unchanged: HashSet<String> = HashSet::new();
    // 本文の行が `--- ` や `+++ ` で始まることがあるため、hunk の残り行数で本文とヘッダを分ける
    let (mut old_left, mut new_left) = (0usize, 0usize);
    for line in patch.lines() {
        if old_left + new_left > 0 {
            let Some(file) = files.last_mut() else { break };
            if let Some(text) = line.strip_prefix('-') {
                old_left = old_left.saturating_sub(1);
                file.removed.extend(significant_lines(text));
            } else if let Some(text) = line.strip_prefix('+') {
                new_left = new_left.saturating_sub(1);
                file.added.extend(significant_lines(text));
            } else if !line.starts_with('\\') {
                old_left = old_left.saturating_sub(1);
                new_left = new_left.saturating_sub(1);
                unchanged.extend(significant_lines(line));
            }
            continue;
        }
        if let Some(header) = line.strip_prefix("diff --git ") {
            settle(files.last_mut(), &mut unchanged);
            files.push(FileChange {
                rel: header_path(header),
                status: 'M',
                ..Default::default()
            });
        } else if let Some(file) = files.last_mut()
            && let Some((key, mode)) = line.rsplit_once(' ')
            && (key.ends_with("mode") || key.starts_with("index "))
        {
            match key {
                "new file mode" => file.status = 'A',
                "deleted file mode" => file.status = 'D',
                _ => {}
            }
            file.is_submodule |= mode == "160000";
        } else if let Some((old, new)) = parse_hunk_header(line) {
            (old_left, new_left) = (old, new);
        }
    }
    settle(files.last_mut(), &mut unchanged);
    merge_same_path(files)
}

/// ファイルの他の場所に元からある行や、移動・字下げだけの行は、書いた証拠にならない。
fn settle(file: Option<&mut FileChange>, unchanged: &mut HashSet<String>) {
    if let Some(file) = file {
        file.added.retain(|line| !unchanged.contains(line));
        file.removed.retain(|line| !unchanged.contains(line));
        drop_lines_on_both_sides(file);
    }
    unchanged.clear();
}

/// `a/path b/path` のパス。--no-renames なので、2 つは必ず同じ。
fn header_path(header: &str) -> String {
    let half = &header[..header.len().saturating_sub(1) / 2];
    // タブや引用符を含むパスは `"a/..."` の形でエスケープされる
    let Some(quoted) = half.strip_prefix("\"a/") else {
        return half.strip_prefix("a/").unwrap_or(half).to_string();
    };
    let mut bytes = Vec::new();
    let mut rest = quoted.trim_end_matches('"').bytes();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(b't') => bytes.push(b'\t'),
            Some(b'n') => bytes.push(b'\n'),
            Some(b'r') => bytes.push(b'\r'),
            Some(digit @ b'0'..=b'3') => {
                let octal = [Some(digit), rest.next(), rest.next()];
                let digits = octal.into_iter().flatten().map(|d| d.wrapping_sub(b'0'));
                bytes.push(digits.fold(0u8, |value, d| value.wrapping_mul(8).wrapping_add(d)));
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let mut parts = line.strip_prefix("@@ -")?.split(' ');
    let count = |range: &str| match range.split_once(',') {
        Some((_, count)) => count.parse().ok(),
        None => Some(1),
    };
    let old = count(parts.next()?)?;
    let new = count(parts.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_is_not_an_object_id() {
        assert!(is_object_id(&"a1".repeat(20)));
        assert!(!is_object_id("--output=/tmp/xxxxxxxxxxxxxxxxxxxxxxxxxx"));
        assert!(!is_object_id("a1b2c3d"));
    }

    #[test]
    fn patch_body_that_looks_like_a_header_stays_in_the_body() {
        // Arrange
        let patch = "diff --git a/docs/a b.md b/docs/a b.md\n\
                     index 1..2 100644\n--- a/docs/a b.md\n+++ b/docs/a b.md\n\
                     @@ -1 +1,2 @@\n--- old heading\n+++ new heading\n+second line\n\
                     diff --git a/gone.rs b/gone.rs\ndeleted file mode 100644\n\
                     --- a/gone.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-fn gone() {}\n";

        // Act
        let files = parse_patch(patch);

        // Assert
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].rel, "docs/a b.md");
        assert!(files[0].removed.contains("-- old heading"));
        assert!(files[0].added.contains("++ new heading"));
        assert!(files[0].added.contains("second line"));
        assert_eq!((files[1].rel.as_str(), files[1].status), ("gone.rs", 'D'));
        assert!(files[1].removed.contains("fn gone() {}"));
    }

    #[test]
    fn only_gitlinks_are_submodules() {
        // Arrange
        let patch = "diff --git a/lib b/lib\nindex 1..2 160000\n@@ -1 +1 @@\n\
                     -Subproject commit 1\n+Subproject commit 2\n\
                     diff --git a/new b/new\nnew file mode 160000\nindex 0..2\n\
                     diff --git a/a.rs b/a.rs\nindex 1..2 100644\n";

        // Act
        let files = parse_patch(patch);

        // Assert
        let flags: Vec<bool> = files.iter().map(|file| file.is_submodule).collect();
        assert_eq!(flags, [true, true, false]);
        assert_eq!(files[1].status, 'A');
    }

    #[test]
    fn quoted_path_starts_its_own_file() {
        // Arrange
        let patch = "diff --git a/a.rs b/a.rs\n@@ -0,0 +1 @@\n+fn first() {}\n\
                     diff --git \"a/x\\ty\\\".rs\" \"b/x\\ty\\\".rs\"\n@@ -0,0 +1 @@\n+fn second() {}\n";

        // Act
        let files = parse_patch(patch);

        // Assert
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].rel, "x\ty\".rs");
        assert!(!files[0].added.contains("fn second() {}"));
    }

    #[test]
    fn lines_that_already_exist_are_not_evidence() {
        // Arrange
        let patch = "diff --git a/a.rs b/a.rs\n@@ -1,3 +1,4 @@\n return None;\n-moved();\n \n\
                     +    return None;\n+    moved();\n";

        // Act
        let files = parse_patch(patch);

        // Assert
        assert!(files[0].added.is_empty(), "{:?}", files[0].added);
        assert!(files[0].removed.is_empty());
    }

    #[test]
    fn worktree_listing_keeps_detached_and_skips_bare() {
        // Arrange
        let listing = "worktree /r/bare\0bare\0\0worktree /r/a\0HEAD 1\0branch refs/heads/feature/x\0\0\
                       worktree /r/b\0HEAD 2\0detached\0\0";

        // Act
        let worktrees = parse_worktrees(listing);

        // Assert
        assert_eq!(worktrees.len(), 2);
        assert_eq!(worktrees[0].branch.as_deref(), Some("feature/x"));
        assert_eq!(worktrees[1].branch, None);
    }
}
