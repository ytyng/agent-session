use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::git::{self, Branch, Commit, FileChange, Repo, Worktree};
use crate::session::Session;
use crate::shell::{self, GitCall, Step};
use crate::trace::{Edit, ShellCommand, Source, lines_of};

/// 権限の確認待ちやサーバーの起動で長くなったコマンドは、たまたま重なった
/// 他のセッションの保存まで含むので、時刻の証拠に使わない。
const MAX_WINDOW_MS: i64 = 15 * 60 * 1000;
const MTIME_SLACK_MS: i64 = 1000;
const COMMIT_SLACK_MS: i64 = 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub enum Target<'a> {
    Changes {
        worktree: &'a Worktree,
        files: &'a [FileChange],
        /// worktree で checkout 中の、デフォルトではないブランチ
        branch: Option<&'a Branch>,
    },
    Branch {
        branch: &'a Branch,
        worktree: Option<&'a Worktree>,
    },
    Worktree(&'a Worktree),
}

#[derive(Default)]
pub struct Evidence {
    pub lines: usize,
    pub total_lines: usize,
    /// バイナリや短い行だけのファイルなど、行では照合できないが、編集の記録があるもの。
    pub plain_files: usize,
    pub saved_files: usize,
    pub touched_files: usize,
    pub total_files: usize,
    pub commits: usize,
    pub total_commits: usize,
    pub created_branch: bool,
    pub created_worktree: bool,
    /// ブランチや worktree を作ったことが証拠になるか。未コミットの変更を書いた証拠にはならない。
    creation_counts: bool,
    /// 全体から見ればわずかで、どのファイルでも主な書き手ではない。
    pub is_minor: bool,
    pub visits: u32,
    visit_distance_ms: i64,
}

impl Evidence {
    /// フォルダを開いていただけのセッション (レビューなど) と、作業したセッションを分ける。
    pub fn is_strong(&self) -> bool {
        self.lines + self.plain_files + self.saved_files + self.commits > 0 || self.creation_counts && self.created()
    }

    fn created(&self) -> bool {
        self.created_branch || self.created_worktree
    }

    fn score(&self) -> f64 {
        let share = |part: usize, total: usize| part as f64 / total.max(1) as f64;
        100.0 * share(self.lines, self.total_lines)
            + 60.0 * share(self.plain_files, self.total_files)
            + 40.0 * share(self.saved_files, self.total_files)
            + 50.0 * share(self.commits, self.total_commits)
            + if self.created() { 20.0 } else { 0.0 }
    }
}

/// 誰が書いたかを 1 つに決めるための主張。記録の確かな方、次に新しい方を採る。
struct Claim {
    source: Source,
    end_ms: i64,
    start_ms: i64,
    owners: BTreeSet<usize>,
}

/// (ファイル, 足した行か, 行)。行では照合できないファイルは、行を空にする。
type Line<'t> = (usize, bool, &'t str);
type Claims<'t> = HashMap<Line<'t>, Claim>;

#[derive(Clone)]
struct Place {
    worktree: Option<PathBuf>,
    is_copy: bool,
    exists: bool,
}

pub struct Matcher<'a> {
    repo: &'a Repo,
    places: RefCell<HashMap<PathBuf, Place>>,
}

impl<'a> Matcher<'a> {
    pub fn new(repo: &'a Repo) -> Self {
        Matcher {
            repo,
            places: RefCell::default(),
        }
    }

    /// 証拠が強い順に並べたセッション。強い証拠が 1 つでもあれば、弱いものは除く。
    pub fn rank(&self, target: &Target, sessions: &[Session]) -> Vec<(usize, Evidence)> {
        let files = target.files();
        let commits = target.commits();
        let mut found: Vec<Evidence> = sessions.iter().map(|session| self.visits(target, session)).collect();
        for evidence in &mut found {
            evidence.total_files = files.len();
            evidence.total_lines = files.iter().map(|f| f.added.len() + f.removed.len()).sum();
            evidence.total_commits = commits.len();
        }
        // ブランチを使った場所は、消えた worktree での作業を見分けるのに使う
        let homes: Vec<Vec<PathBuf>> = sessions.iter().map(|session| branch_homes(target, session)).collect();

        self.credit_commits(target, &commits, sessions, &homes, &mut found);
        let main_writers = self.credit_lines(target, sessions, &homes, &mut found);
        self.credit_saves(target, sessions, &mut found);
        for ((session, homes), evidence) in sessions.iter().zip(&homes).zip(&mut found) {
            evidence.created_branch = self.creates_branch(target, session, homes);
            evidence.created_worktree = self.creates_worktree(target, session);
            evidence.creation_counts = !matches!(target, Target::Changes { .. });
        }

        let mut found: Vec<(usize, Evidence)> = found.into_iter().enumerate().collect();
        if found.iter().any(|(_, evidence)| evidence.is_strong()) {
            found.retain(|(_, evidence)| evidence.is_strong());
            found.sort_by(|a, b| b.1.score().total_cmp(&a.1.score()));
            let floor = found[0].1.score() / 10.0;
            for (index, evidence) in &mut found {
                evidence.is_minor = evidence.score() < floor
                    && evidence.commits + evidence.saved_files + evidence.plain_files == 0
                    && !evidence.created()
                    && !main_writers.contains(index);
            }
        } else {
            found.retain(|(_, evidence)| evidence.visits > 0);
            found.sort_by_key(|(_, e)| (Reverse(e.created()), e.visit_distance_ms, Reverse(e.visits)));
        }
        found
    }

    /// 戻り値は、どれかのファイルで一番多く書いたセッション。
    fn credit_lines(
        &self,
        target: &Target,
        sessions: &[Session],
        homes: &[Vec<PathBuf>],
        found: &mut [Evidence],
    ) -> BTreeSet<usize> {
        let files = target.files();
        if files.is_empty() {
            return BTreeSet::new();
        }
        let by_name = index_by_name(files);
        // ブランチの最後のコミットより後の編集は、そのコミットには入っていない
        let deadline = match target {
            Target::Branch { branch, .. } => branch
                .commits
                .iter()
                .map(|commit| commit.committer_s * 1000 + COMMIT_SLACK_MS)
                .max(),
            _ => None,
        };
        let in_time = |start_ms: i64| deadline.is_none_or(|deadline| start_ms <= deadline);

        let mut claims = Claims::new();
        for (owner, session) in sessions.iter().enumerate() {
            let homes = &homes[owner];
            let traces = || session.traces.iter();
            // ブランチを checkout しただけでも、その全部の行が混ざった差分に入る。
            // 未コミットの行は checkout では現れないので、混ざっていてもそのセッションの編集
            let accepts_mixed = matches!(target, Target::Changes { .. }) || found[owner].commits > 0;
            for edit in traces().flat_map(|trace| &trace.edits) {
                let is_mixed = edit.source == Source::Mixed;
                if !in_time(edit.start_ms) || is_mixed && !accepts_mixed {
                    continue;
                }
                if edit.deleted {
                    let gone = files.iter().enumerate().filter(|(_, f)| f.status == 'D');
                    for (index, file) in gone {
                        if self.removes(target, edit, file, homes) {
                            claim_removed_file(&mut claims, index, file, edit, owner);
                        }
                    }
                } else if let Some(index) = self.edited_file(target, &by_name, &edit.path, homes) {
                    claim_edit(&mut claims, index, &files[index], edit, owner);
                }
            }
            for command in traces().flat_map(|trace| &trace.commands) {
                if command.has_diff || !in_time(command.start_ms) {
                    continue;
                }
                // 照合は重いので、ファイル名が出てくるコマンドだけ調べる
                let named = || by_name.keys().any(|name| command.text.contains(name));
                if named() && !command.is_read_only() && !command.failed_alone() {
                    for (index, line) in self.written_lines(target, session, command, homes, &by_name) {
                        let times = (command.start_ms, command.end_ms);
                        offer(&mut claims, (index, true, line), Source::Command, times, owner);
                    }
                }
            }
        }

        let mut written: HashMap<(usize, usize), usize> = HashMap::new();
        for ((index, _, line), claim) in &claims {
            for &owner in &claim.owners {
                if line.is_empty() {
                    found[owner].plain_files += 1;
                } else {
                    found[owner].lines += 1;
                }
                *written.entry((*index, owner)).or_default() += 1;
            }
        }
        let mut most: HashMap<usize, usize> = HashMap::new();
        for ((index, owner), lines) in &written {
            found[*owner].touched_files += 1;
            let most = most.entry(*index).or_default();
            *most = (*most).max(*lines);
        }
        written
            .into_iter()
            .filter(|((index, _), lines)| most[index] == *lines)
            .map(|((_, owner), _)| owner)
            .collect()
    }

    /// コマンドの文字列に書かれた行のうち、対象のファイルに書いたもの。
    /// ヒアドキュメントでの編集は、差分の記録が無いログではここにだけ残る。
    fn written_lines<'t>(
        &self,
        target: &Target<'t>,
        session: &Session,
        command: &ShellCommand,
        homes: &[PathBuf],
        by_name: &HashMap<&str, Vec<usize>>,
    ) -> Vec<(usize, &'t str)> {
        let worktrees = self.repo.worktrees.iter().map(|w| &w.path);
        let roots: Vec<&str> = worktrees
            .chain(homes)
            .filter_map(|path| path.file_name()?.to_str())
            .collect();
        let mut found = Vec::new();
        // 書いたファイルと、同じコマンドの中で読んだだけのファイルを混ぜないように、パイプごとに見る
        for steps in command.steps.chunk_by(|a, b| a.pipeline == b.pipeline) {
            let runs_here = |step: &Step| self.runs_in(target, step, homes);
            if steps.iter().all(Step::is_read_only) || !steps.iter().any(runs_here) {
                continue;
            }
            let parts = steps.iter().flat_map(|step| {
                let words = step.words.iter().chain(&step.targets);
                words.chain(std::iter::once(&step.body))
            });
            let text = parts.map(String::as_str).collect::<Vec<_>>().join("\n");
            let written = lines_of(&text);
            // 書き込み先が分かる時、本文に出てくるファイル名は、書き込み先ではなく話題かもしれない
            let outputs: Option<Vec<PathBuf>> = steps.iter().all(Step::writes_only_outputs).then(|| {
                let paths = steps.iter().flat_map(Step::written_paths);
                paths.map(|path| crate::real_path(&path)).collect()
            });
            let is_script = || {
                let outputs = outputs.iter().flatten();
                outputs.into_iter().any(|path| runs_file(session, path))
            };
            let follows_names = outputs.is_none() || is_script();
            for (index, file) in target.files().iter().enumerate() {
                let is_output = outputs
                    .iter()
                    .flatten()
                    .any(|path| self.is_target_path(target, path, Path::new(&file.rel), homes));
                if is_output || follows_names && names_file(&text, &file.rel, by_name, &roots) {
                    let lines = written.iter().filter_map(|line| file.added.get(line));
                    found.extend(lines.map(|line| (index, line.as_str())));
                }
            }
        }
        found
    }

    /// 編集したパスが、対象のどのファイルか。
    fn edited_file(
        &self,
        target: &Target,
        by_name: &HashMap<&str, Vec<usize>>,
        path: &Path,
        homes: &[PathBuf],
    ) -> Option<usize> {
        let candidates = by_name.get(path.file_name()?.to_str()?)?;
        let files = target.files();
        candidates
            .iter()
            .copied()
            .find(|&index| self.is_target_path(target, path, Path::new(&files[index].rel), homes))
    }

    fn is_target_path(&self, target: &Target, path: &Path, rel: &Path, homes: &[PathBuf]) -> bool {
        if let Target::Changes { worktree, .. } = target {
            return path == worktree.path.join(rel);
        }
        path.ends_with(rel)
            && path
                .ancestors()
                .nth(rel.components().count())
                .is_some_and(|root| self.is_repo_root(root, homes))
    }

    /// ファイルそのものか、その親フォルダを消したか。
    fn removes(&self, target: &Target, edit: &Edit, file: &FileChange, homes: &[PathBuf]) -> bool {
        Path::new(&file.rel)
            .ancestors()
            .filter(|part| !part.as_os_str().is_empty())
            .any(|part| self.is_target_path(target, &edit.path, part, homes))
    }

    fn is_repo_root(&self, root: &Path, homes: &[PathBuf]) -> bool {
        let is_root =
            self.repo.worktrees.iter().any(|w| w.path == root) || root.join(".git").exists() || !root.exists();
        is_root && self.is_in_repo(root, homes)
    }

    /// このリポジトリの作業コピーの中か。別の clone と、消えた worktree も含む。
    fn is_in_repo(&self, path: &Path, homes: &[PathBuf]) -> bool {
        let place = self.place(path);
        if place.worktree.is_some() || place.is_copy {
            return true;
        }
        if place.exists {
            return false;
        }
        let name = self.repo.root.file_name();
        path.components().any(|part| Some(part.as_os_str()) == name)
            || homes
                .iter()
                .any(|home| path.starts_with(home) || home.starts_with(path))
    }

    fn place(&self, path: &Path) -> Place {
        if let Some(place) = self.places.borrow().get(path) {
            return place.clone();
        }
        let real = crate::real_path(path);
        // 入れ子の worktree があるので、最も深いものを選ぶ
        let containing = self.repo.worktrees.iter().filter(|w| real.starts_with(&w.path));
        let worktree = containing
            .max_by_key(|w| w.path.as_os_str().len())
            .map(|w| w.path.clone());
        let exists = real.exists();
        let is_copy = worktree.is_none()
            && exists
            && self.repo.origin.is_some()
            && real
                .ancestors()
                .find(|dir| dir.join(".git").exists())
                .is_some_and(|root| git::origin_url(root) == self.repo.origin);
        let place = Place {
            worktree,
            is_copy,
            exists,
        };
        self.places.borrow_mut().insert(path.to_path_buf(), place.clone());
        place
    }

    /// 対象の場所で動いたか、対象のパスを引数に取ったか。1 回の呼び出しの中でも、
    /// `git status; cd /other && ...` のように場所が変わるので、Step ごとに見る。
    fn runs_in(&self, target: &Target, step: &Step, homes: &[PathBuf]) -> bool {
        places_of(step).any(|path| self.is_target_place(target, &path, homes))
            // 別のフォルダから動かしたスクリプトが、絶対パスで編集することがある
            || self.repo.worktrees.iter().any(|worktree| {
                path_spellings(&worktree.path)
                    .iter()
                    .any(|path| step.body.contains(&format!("{path}/")))
                    && self.is_target_place(target, &worktree.path, homes)
            })
    }

    fn is_target_place(&self, target: &Target, path: &Path, homes: &[PathBuf]) -> bool {
        match target {
            Target::Changes { worktree, .. } => self.place(path).worktree.as_ref() == Some(&worktree.path),
            _ => self.is_in_repo(path, homes),
        }
    }

    /// ファイルの保存時刻が、あるセッションの操作の実行中だったものを数える。
    fn credit_saves(&self, target: &Target, sessions: &[Session], found: &mut [Evidence]) {
        let Target::Changes { worktree, files, .. } = target else {
            return;
        };
        for file in *files {
            let Some(mtime) = file.mtime_ms else { continue };
            let path = worktree.path.join(&file.rel);
            let covers = |start: i64, end: i64| {
                end.saturating_sub(start) <= MAX_WINDOW_MS
                    && (start..=end.saturating_add(MTIME_SLACK_MS)).contains(&mtime)
            };
            let mut owner = only_owner(sessions, |session| {
                let edits = session.traces.iter().flat_map(|trace| &trace.edits);
                edits
                    .filter(|edit| covers(edit.start_ms, edit.end_ms) && edit.path == path)
                    .map(|edit| edit.start_ms)
                    .min()
            });
            if owner == Owner::Nobody {
                owner = only_owner(sessions, |session| {
                    let commands = session.traces.iter().flat_map(|trace| &trace.commands);
                    commands
                        .filter(|command| {
                            covers(command.start_ms, command.end_ms)
                                && !command.has_diff
                                && command
                                    .steps
                                    .iter()
                                    .any(|step| step.may_write(&path) && self.runs_in(target, step, &[]))
                        })
                        .map(|command| command.start_ms)
                        .min()
                });
            }
            for index in owner.sessions() {
                found[index].saved_files += 1;
            }
        }
    }

    fn credit_commits(
        &self,
        target: &Target,
        commits: &[&Commit],
        sessions: &[Session],
        homes: &[Vec<PathBuf>],
        found: &mut [Evidence],
    ) {
        for commit in commits {
            let commands = |session: &'_ Session, test: &dyn Fn(&ShellCommand) -> bool| {
                let commands = session.traces.iter().flat_map(|trace| &trace.commands);
                commands
                    .filter(|command| test(command))
                    .map(|command| command.start_ms)
                    .min()
            };
            // ハッシュが一致すれば、どこで実行したかは問わない
            let mut owner = only_owner(sessions, |session| {
                commands(session, &|command| {
                    let mut shas = command.commit_shas.iter();
                    shas.any(|sha| commit.sha.starts_with(sha.as_str())) && !command.is_read_only()
                })
            });
            if owner == Owner::Nobody {
                let mut homes = homes.iter();
                owner = only_owner(sessions, |session| {
                    let homes = homes.next().map_or(&[][..], Vec::as_slice);
                    commands(session, &|command| self.commits_at(target, command, commit, homes))
                });
            }
            for index in owner.sessions() {
                found[index].commits += 1;
            }
        }
    }

    fn commits_at(&self, target: &Target, command: &ShellCommand, commit: &Commit, homes: &[PathBuf]) -> bool {
        let on_time = || {
            let mut times = [commit.author_s, commit.committer_s].into_iter();
            times.any(|at| covers_second(command, at))
        };
        let mut shown = command.shown_shas.iter();
        if shown.any(|sha| commit.sha.starts_with(sha.as_str())) {
            return on_time() && !command.is_read_only();
        }
        // ハッシュの分かるコマンドが、別のコミットをしたことは確か
        if !command.commit_shas.is_empty() {
            return false;
        }
        // rebase や amend の後も、author の時刻には最初に commit したセッションが残る
        let in_time = command.end_ms.saturating_sub(command.start_ms) <= MAX_WINDOW_MS && on_time();
        in_time
            && !command.failed_alone()
            && command.steps.iter().filter_map(Step::git).any(|call| {
                call.makes_commits()
                    && self.is_in_repo(&call.dir, homes)
                    && !self.is_on_other_branch(target, command, &call.dir)
            })
    }

    /// 対象のブランチ用の worktree ができた後に、違う worktree で実行した操作か。
    fn is_on_other_branch(&self, target: &Target, command: &ShellCommand, dir: &Path) -> bool {
        let Some(linked) = target.linked_worktree() else {
            return false;
        };
        let existed = linked.created_ms.is_some_and(|at| at <= command.start_ms);
        let here = self.place(dir).worktree;
        existed && here.is_some_and(|here| here != linked.path)
    }

    fn creates_worktree(&self, target: &Target, session: &Session) -> bool {
        let Some(linked) = target.linked_worktree() else {
            return false;
        };
        let mut entered = session.traces.iter().flat_map(|t| &t.entered_worktrees);
        if entered.any(|path| linked.path == crate::real_path(path)) {
            return true;
        }
        let mut commands = session.traces.iter().flat_map(|trace| &trace.commands);
        commands.any(|command| {
            // 同じパスを作ろうとして失敗しただけのセッションを、作成時刻で除く
            linked.created_ms.is_none_or(|at| covers_second(command, at / 1000))
                && command.steps.iter().filter_map(Step::git).any(|call| {
                    let added = call.added_worktree();
                    added.is_some_and(|path| crate::real_path(&path) == linked.path)
                })
        })
    }

    fn creates_branch(&self, target: &Target, session: &Session, homes: &[PathBuf]) -> bool {
        let Some(branch) = target.branch() else {
            return false;
        };
        let commands = || session.traces.iter().flat_map(|trace| &trace.commands);
        let calls = |command: &'_ ShellCommand, test: &dyn Fn(&GitCall) -> bool| {
            let mut calls = command.steps.iter().filter_map(Step::git);
            calls.any(|call| test(&call))
        };
        // 名前を変えたブランチは、作った時刻だけで見分ける
        let renamed = commands().any(|command| calls(command, &|call| call.renamed_branch() == Some(&branch.name)));
        commands().any(|command| {
            let on_time = match branch.created_s {
                Some(at) => covers_second(command, at),
                None => !command.failed,
            };
            on_time
                && calls(command, &|call| {
                    call.created_branch()
                        .is_some_and(|(name, _)| name == branch.name || renamed && branch.created_s.is_some())
                        && self.is_in_repo(&call.dir, homes)
                })
        })
    }

    fn visits(&self, target: &Target, session: &Session) -> Evidence {
        let newest_change = match target {
            Target::Changes { .. } => target.last_change_ms(),
            _ => None,
        };
        let mut evidence = Evidence {
            visit_distance_ms: i64::MAX,
            ..Default::default()
        };
        let visits = session.traces.iter().flat_map(|trace| &trace.visits);
        for ((cwd, branch), visit) in visits {
            let cwd = Path::new(cwd);
            let here = self.place(cwd).worktree;
            let matches = match target {
                Target::Changes { worktree, .. } => {
                    let first = visit.first_ms.saturating_sub(DAY_MS);
                    let last = visit.last_ms.saturating_add(DAY_MS);
                    here.as_ref() == Some(&worktree.path) && newest_change.is_none_or(|at| (first..=last).contains(&at))
                }
                Target::Branch { branch: wanted, .. } => {
                    *branch == wanted.name && self.is_in_repo(cwd, &[])
                        || here.is_some() && here.as_ref() == target.linked_worktree().map(|w| &w.path)
                }
                Target::Worktree(worktree) => here.as_ref() == Some(&worktree.path),
            };
            if matches {
                evidence.visits += visit.count;
                let distance = newest_change.map_or(visit.last_ms.saturating_neg(), |at| {
                    visit.last_ms.saturating_sub(at).saturating_abs()
                });
                evidence.visit_distance_ms = evidence.visit_distance_ms.min(distance);
            }
        }
        evidence
    }
}

impl<'a> Target<'a> {
    fn files(&self) -> &'a [FileChange] {
        match self {
            Target::Changes { files, .. } => files,
            Target::Branch { branch, .. } => &branch.files,
            Target::Worktree(_) => &[],
        }
    }

    fn commits(&self) -> Vec<&'a Commit> {
        match self {
            // submodule の中のコミットは、親では未コミットの変更になる
            Target::Changes { files, .. } => files.iter().flat_map(|f| &f.commits).collect(),
            Target::Branch { branch, .. } => branch.commits.iter().collect(),
            Target::Worktree(_) => Vec::new(),
        }
    }

    fn branch(&self) -> Option<&'a Branch> {
        match self {
            Target::Changes { branch, .. } => *branch,
            Target::Branch { branch, .. } => Some(branch),
            Target::Worktree(_) => None,
        }
    }

    pub fn last_change_ms(&self) -> Option<i64> {
        match self {
            Target::Changes { files, .. } => files.iter().filter_map(|f| f.mtime_ms).max(),
            Target::Branch { branch, .. } => branch.commits.first().map(|c| c.committer_s * 1000),
            Target::Worktree(worktree) => worktree.created_ms,
        }
    }

    fn linked_worktree(&self) -> Option<&'a Worktree> {
        let worktree = match self {
            Target::Changes { worktree, .. } | Target::Worktree(worktree) => Some(*worktree),
            Target::Branch { worktree, .. } => *worktree,
        };
        worktree.filter(|w| !w.is_main)
    }
}

#[derive(PartialEq)]
enum Owner {
    Nobody,
    /// 並行して動いていたセッションのどちらかは、時刻だけでは決まらない
    Unclear,
    Known(Vec<usize>),
}

impl Owner {
    fn sessions(self) -> Vec<usize> {
        match self {
            Owner::Known(sessions) => sessions,
            Owner::Nobody | Owner::Unclear => Vec::new(),
        }
    }
}

/// 操作の開始時刻が同じなら、会話の fork で写されたログなので、同じ操作とみなす。
fn only_owner(sessions: &[Session], mut started: impl FnMut(&Session) -> Option<i64>) -> Owner {
    let found: Vec<(usize, i64)> = sessions
        .iter()
        .enumerate()
        .filter_map(|(index, session)| Some((index, started(session)?)))
        .collect();
    match found.first() {
        None => Owner::Nobody,
        Some((_, first)) if found.iter().all(|(_, start)| start == first) => {
            Owner::Known(found.into_iter().map(|(index, _)| index).collect())
        }
        Some(_) => Owner::Unclear,
    }
}

/// セッションが、対象のブランチを使ったフォルダ。
fn branch_homes(target: &Target, session: &Session) -> Vec<PathBuf> {
    let Some(branch) = target.branch().filter(|b| b.name != git::DETACHED) else {
        return Vec::new();
    };
    let mut homes = BTreeSet::new();
    for trace in &session.traces {
        let visited = trace.visits.keys().filter(|(_, name)| *name == branch.name);
        homes.extend(visited.map(|(cwd, _)| PathBuf::from(cwd)));
        let steps = trace.commands.iter().flat_map(|command| &command.steps);
        for call in steps.filter_map(Step::git) {
            if call.args.contains(&branch.name) {
                homes.extend(call.added_worktree());
            }
        }
    }
    homes.into_iter().collect()
}

fn places_of(step: &Step) -> impl Iterator<Item = PathBuf> + '_ {
    let dir = step.git().map_or_else(|| step.dir.clone(), |call| call.dir);
    std::iter::once(dir).chain(step.paths()).chain(step.written_paths())
}

fn index_by_name(files: &[FileChange]) -> HashMap<&str, Vec<usize>> {
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        by_name.entry(base_name(&file.rel)).or_default().push(index);
    }
    by_name
}

pub fn base_name(rel: &str) -> &str {
    rel.trim_end_matches('/').rsplit('/').next().unwrap_or(rel)
}

fn offer<'t>(claims: &mut Claims<'t>, line: Line<'t>, source: Source, times: (i64, i64), owner: usize) {
    let (start_ms, end_ms) = times;
    let claim = claims.entry(line).or_insert(Claim {
        source,
        end_ms,
        start_ms,
        owners: BTreeSet::new(),
    });
    let new = (source, end_ms, start_ms);
    let current = (claim.source, claim.end_ms, claim.start_ms);
    if new > current {
        (claim.source, claim.end_ms, claim.start_ms) = new;
        claim.owners.clear();
    }
    if new >= current {
        claim.owners.insert(owner);
    }
}

fn claim_edit<'t>(claims: &mut Claims<'t>, index: usize, file: &'t FileChange, edit: &Edit, owner: usize) {
    let times = (edit.start_ms, edit.end_ms);
    for line in edit.added.iter().filter_map(|line| file.added.get(line)) {
        offer(claims, (index, true, line), edit.source, times, owner);
    }
    for line in edit.removed.iter().filter_map(|line| file.removed.get(line)) {
        offer(claims, (index, false, line), edit.source, times, owner);
    }
    // 以前にコミットされた編集は、今の変更を書いた証拠にならない
    let is_current = file.committed_s.is_none_or(|at| edit.end_ms / 1000 >= at);
    if file.has_no_lines() && is_current && edit.source != Source::Mixed {
        offer(claims, (index, true, ""), edit.source, times, owner);
    }
}

fn claim_removed_file<'t>(claims: &mut Claims<'t>, index: usize, file: &'t FileChange, edit: &Edit, owner: usize) {
    let times = (edit.start_ms, edit.end_ms);
    for line in &file.removed {
        offer(claims, (index, false, line), edit.source, times, owner);
    }
    if file.has_no_lines() {
        offer(claims, (index, true, ""), edit.source, times, owner);
    }
}

/// そのセッションが、書いたファイルをスクリプトとして実行したか。
fn runs_file(session: &Session, path: &Path) -> bool {
    let commands = session.traces.iter().flat_map(|trace| &trace.commands);
    commands.flat_map(|command| &command.steps).any(|step| {
        !step.writes_only_outputs()
            && step.words.iter().any(|word| {
                word.ends_with(base_name(&path.to_string_lossy()))
                    && crate::real_path(&shell::resolve(&step.dir, word)) == path
            })
    })
}

/// コマンドの中に、そのファイルを指す書き方があるか。
fn names_file(text: &str, rel: &str, by_name: &HashMap<&str, Vec<usize>>, roots: &[&str]) -> bool {
    let name = base_name(rel);
    let is_unique = by_name[name].len() == 1;
    text.match_indices(name).any(|(at, _)| {
        let is_path_char = |c: char| c.is_alphanumeric() || "/._-+@$~{}".contains(c);
        let after = &text[at + name.len()..];
        if after.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-') {
            return false;
        }
        let before = &text[..at];
        let start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_path_char(*c))
            .last()
            .map_or(at, |(start, _)| start);
        let folders = &before[start..];
        if folders.is_empty() {
            // index.ts のような同名のファイルがある時は、名前だけでは決められない
            return is_unique;
        }
        if !folders.ends_with('/') {
            return false;
        }
        // 変数の値や `..` の行き先は分からないので、その後ろだけを比べる
        let known: Vec<&str> = folders
            .rsplit('/')
            .skip(1)
            .take_while(|part| !part.contains(['$', '~']) && !matches!(*part, "." | ".." | ""))
            .collect();
        let expected: Vec<&str> = rel.rsplit('/').skip(1).collect();
        // リポジトリより上まで書かれていれば、その境目はリポジトリのフォルダの名前になる
        known.iter().zip(&expected).all(|(part, expected)| part == expected)
            && known.get(expected.len()).is_none_or(|root| roots.contains(root))
    })
}

fn covers_second(command: &ShellCommand, at_s: i64) -> bool {
    (command.start_ms / 1000..=command.end_ms / 1000 + 1).contains(&at_s)
}

/// ログの行を絞り込む時に探す、ホームの下のパスの書かれ方。
pub fn path_spellings(path: &Path) -> Vec<String> {
    let text = path.to_string_lossy().into_owned();
    // Codex の cwd は file:// の URL で、日本語や空白がエスケープされている
    let mut spellings = vec![url_path(&text), text];
    if let Ok(rel) = path.strip_prefix(crate::home()) {
        spellings.push(format!("~/{}", rel.display()));
        spellings.push(format!("$HOME/{}", rel.display()));
    }
    if let Some(name) = path.file_name() {
        spellings.push(format!("../{}", name.to_string_lossy()));
    }
    spellings
}

fn url_path(path: &str) -> String {
    let mut url = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_graphic() && !b"\"#<>?`{}%".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_record_takes_the_line_and_a_fork_shares_it() {
        // Arrange
        let mut claims = Claims::new();
        let line = (0, true, "fn main() {}");

        // Act
        offer(&mut claims, line, Source::Recorded, (10, 20), 0);
        offer(&mut claims, line, Source::Command, (90, 99), 1);
        offer(&mut claims, line, Source::Recorded, (30, 40), 2);
        offer(&mut claims, line, Source::Recorded, (30, 40), 3);
        offer(&mut claims, line, Source::Recorded, (5, 6), 4);

        // Assert
        assert_eq!(claims[&line].owners, BTreeSet::from([2, 3]));
    }

    #[test]
    fn file_is_named_only_by_a_matching_path() {
        // Arrange
        let files = ["app/src/main.rs", "README.md"].map(|rel| FileChange {
            rel: rel.to_string(),
            ..Default::default()
        });
        let by_name = index_by_name(&files);
        let names = |text: &str, rel: &str| names_file(text, rel, &by_name, &["repo"]);

        // Act / Assert
        assert!(names("cat > src/main.rs", "app/src/main.rs"));
        assert!(names("open('/w/repo/app/src/main.rs')", "app/src/main.rs"));
        assert!(names("open(base / 'main.rs')", "app/src/main.rs"));
        assert!(names("cat > $D/main.rs", "app/src/main.rs"));
        assert!(!names("cat > other/src/main.rs", "app/src/main.rs"));
        assert!(!names("cat > domain.rs", "app/src/main.rs"));
        assert!(names("cat > ../repo/README.md", "README.md"));
        assert!(!names("cat > docs/README.md", "README.md"));
        assert!(!names("cat > /w/other/README.md", "README.md"));
    }

    #[test]
    fn url_path_escapes_only_what_codex_escapes() {
        assert_eq!(url_path("/a/日 x-1.2_(b)"), "/a/%E6%97%A5%20x-1.2_(b)");
    }
}
