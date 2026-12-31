//! ログに残ったシェルのコマンドから、どのフォルダで何をしたかを読み取る。
//! 文字列の部分一致では、引数・引用符の中の文章・ヒアドキュメントの本文を操作と取り違える。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// `;` `&&` `|` などで区切った 1 つのコマンド。
#[derive(Debug, PartialEq)]
pub struct Step {
    pub dir: PathBuf,
    pub words: Vec<String>,
    /// リダイレクトの書き込み先。
    pub targets: Vec<String>,
    /// ヒアドキュメントの本文。
    pub body: String,
    /// `|` でつながったコマンドは同じ番号になる。
    pub pipeline: usize,
}

/// 変数や `cd` を解く前の Step。
#[derive(Default)]
struct RawStep {
    words: Vec<String>,
    targets: Vec<String>,
    body: String,
    pipeline: usize,
    scope: usize,
}

pub struct GitCall<'a> {
    pub dir: PathBuf,
    pub verb: &'a str,
    pub args: &'a [String],
}

#[derive(Debug, PartialEq)]
pub enum Restored {
    Nothing,
    Paths(Vec<PathBuf>),
    Everything,
}

impl Restored {
    pub fn contains(&self, path: &Path) -> bool {
        match self {
            Restored::Nothing => false,
            Restored::Paths(paths) => paths.iter().any(|restored| path.starts_with(restored)),
            Restored::Everything => true,
        }
    }
}

pub fn parse(text: &str, cwd: &Path) -> Vec<Step> {
    let mut steps = Vec::new();
    let (raw_steps, parents) = split(text);
    // サブシェルの中の cd は、外には効かない
    let mut dirs: Vec<Option<PathBuf>> = vec![None; parents.len()];
    dirs[0] = Some(cwd.to_path_buf());
    let mut variables: HashMap<String, String> = HashMap::new();
    for raw in raw_steps {
        let mut outer = raw.scope;
        while dirs[outer].is_none() {
            outer = parents[outer];
        }
        let mut dir = dirs[outer].clone().unwrap_or_default();
        let mut words = raw.words;
        for word in &mut words {
            *word = expand(word, &variables);
        }
        let start = words.iter().position(|word| !is_prefix(word));
        for word in &words[..start.unwrap_or(words.len())] {
            if let Some((name, value)) = assignment(word) {
                variables.insert(name.to_string(), value.to_string());
            }
        }
        let Some(start) = start else { continue };
        let mut words = words.split_off(start);
        if words[0] == "cd" {
            // 値の分からない変数や `cd -` の行き先は追えないので、動かなかったことにする
            let target = words[1..].iter().find(|word| !word.starts_with(['-', '$']));
            if let Some(target) = target {
                dir = resolve(&dir, target);
            }
            // フォルダを使ったことは残す
            words.truncate(1);
        }
        dirs[raw.scope] = Some(dir.clone());
        let targets = raw.targets.iter().map(|target| expand(target, &variables));
        steps.push(Step {
            dir,
            words,
            targets: targets.collect(),
            body: raw.body,
            pipeline: raw.pipeline,
        });
    }
    steps
}

impl Step {
    pub fn git(&self) -> Option<GitCall<'_>> {
        if self.program() != "git" {
            return None;
        }
        let mut dir = self.dir.clone();
        let mut at = 1;
        loop {
            match self.words.get(at)?.as_str() {
                "-C" => {
                    dir = resolve(&dir, self.words.get(at + 1)?);
                    at += 2;
                }
                "-c" => at += 2,
                option if option.starts_with('-') => at += 1,
                verb => {
                    return Some(GitCall {
                        dir,
                        verb,
                        args: &self.words[at + 1..],
                    });
                }
            }
        }
    }

    fn program(&self) -> &str {
        let word = &self.words[0];
        word.rsplit('/').next().unwrap_or(word)
    }

    /// `rm` や `mv` で、元の場所から無くなるパス。
    pub fn removed_paths(&self) -> Vec<PathBuf> {
        let (dir, verb, args) = match self.git() {
            Some(call) => (call.dir, call.verb, call.args),
            None => (self.dir.clone(), self.program(), &self.words[1..]),
        };
        let is_git = self.program() == "git";
        if is_git && args.iter().any(|arg| arg == "-n" || arg == "--dry-run") {
            return Vec::new();
        }
        let mut paths: Vec<&String> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
        match verb {
            "rm" | "gomi" | "trash" => {}
            "mv" => {
                paths.pop();
            }
            _ => return Vec::new(),
        }
        paths.into_iter().map(|path| resolve(&dir, path)).collect()
    }

    /// コマンドの書き方から、書き込み先だと分かるパス。
    pub fn written_paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        let download = self
            .words
            .iter()
            .position(|word| self.program() == "curl" && is_output_option(word))
            .and_then(|at| self.words.get(at + 1));
        let targets = self.targets.iter().chain(download);
        targets
            .map(|target| resolve(&self.dir, target))
            .filter(|path| !path.starts_with("/dev"))
    }

    /// `path` を書いた可能性があるか。整形ツールなどは、ファイル名を書かずに実行される。
    pub fn may_write(&self, path: &Path) -> bool {
        if self.writes_only_outputs() {
            return self.written_paths().any(|written| written == path);
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        !self.is_inline_script() || self.body.contains(&*name) || self.words.iter().any(|word| word.contains(&*name))
    }

    /// `python3 -c` のように、その場で書いたスクリプトを動かすコマンドか。
    fn is_inline_script(&self) -> bool {
        let name = self.program();
        let is_interpreter = ["python", "node", "ruby", "perl", "bun", "deno"]
            .iter()
            .any(|interpreter| name.starts_with(interpreter));
        let inline = |word: &String| matches!(word.as_str(), "-" | "-c" | "-e");
        is_interpreter && (!self.body.is_empty() || self.words[1..].iter().any(inline))
    }

    /// 引数に書かれたパスのうち、基準のフォルダを間違えようがないもの。
    pub fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.words
            .iter()
            .filter(|word| word.len() < 1000 && !word.contains('\n'))
            .filter(|word| ["/", "~/", "../"].iter().any(|start| word.starts_with(start)))
            .map(|word| resolve(&self.dir, word))
    }

    /// ファイルを変えないと言い切れるコマンドか。分からないものは false。
    pub fn is_read_only(&self) -> bool {
        self.writes_only_outputs() && self.written_paths().next().is_none()
    }

    /// リダイレクトなどで指定した書き込み先のほかには、ファイルを変えないプログラムか。
    pub fn writes_only_outputs(&self) -> bool {
        if let Some(call) = self.git() {
            const VERBS: [&str; 19] = [
                "add",
                "blame",
                "branch",
                "cat-file",
                "describe",
                "diff",
                "fetch",
                "for-each-ref",
                "grep",
                "log",
                "ls-files",
                "merge-base",
                "push",
                "reflog",
                "remote",
                "rev-list",
                "rev-parse",
                "show",
                "status",
            ];
            return VERBS.contains(&call.verb);
        }
        let has = |start: &str| self.words.iter().any(|word| word.starts_with(start));
        match self.program() {
            "sed" => !has("-i") && !has("--in-place"),
            "find" => !has("-delete") && !has("-exec"),
            "gh" => !has("checkout") && !has("clone") && !has("download"),
            "curl" => !has("-O") && !has("--remote-name"),
            // ここで起動したエージェントの編集は、そのエージェント自身のログに残る
            "codex" | "claude" => true,
            name => {
                const NAMES: [&str; 42] = [
                    "[", "awk", "basename", "bat", "cat", "cd", "cmp", "cut", "date", "diff", "dirname", "done", "du",
                    "echo", "egrep", "exit", "false", "fi", "file", "for", "grep", "head", "jq", "less", "ls", "md5",
                    "nl", "printf", "ps", "pwd", "realpath", "rg", "shasum", "sleep", "sort", "stat", "tail", "test",
                    "tr", "true", "uniq", "wc",
                ];
                NAMES.contains(&name)
            }
        }
    }
}

impl GitCall<'_> {
    /// このコマンドが新しく作るブランチの名前と、分岐元。
    pub fn created_branch(&self) -> Option<(&str, Option<&str>)> {
        let (long, short) = match self.verb {
            "checkout" | "worktree" => ("--orphan", ['b', 'B']),
            _ => ("--create", ['c', 'C']),
        };
        // `-qc` のようにまとめて書かれることがある
        let creates =
            |arg: &String| arg == long || arg.starts_with('-') && !arg.starts_with("--") && arg.ends_with(short);
        let flag = || self.args.iter().position(creates);
        match self.verb {
            "checkout" | "switch" => {
                let at = flag()?;
                let start = self.args.get(at + 2).filter(|arg| !arg.starts_with('-'));
                Some((self.args.get(at + 1)?, start.map(String::as_str)))
            }
            "worktree" if self.args.first()? == "add" => Some((self.args.get(flag()? + 1)?, None)),
            "branch" if !self.args.first()?.starts_with('-') => {
                Some((&self.args[0], self.args.get(1).map(String::as_str)))
            }
            _ => None,
        }
    }

    pub fn added_worktree(&self) -> Option<PathBuf> {
        if self.verb != "worktree" || self.args.first()? != "add" {
            return None;
        }
        let mut args = self.args[1..].iter();
        while let Some(arg) = args.next() {
            if matches!(arg.as_str(), "-b" | "-B" | "--reason") {
                args.next();
            } else if !arg.starts_with('-') {
                return Some(resolve(&self.dir, arg));
            }
        }
        None
    }

    /// `git branch -m` で付けた新しい名前。
    pub fn renamed_branch(&self) -> Option<&str> {
        let flag = self.args.first()?.as_str();
        let renames = self.verb == "branch" && matches!(flag, "-m" | "-M" | "--move");
        self.args[1..].last().filter(|_| renames).map(String::as_str)
    }

    /// コミットになっていないかもしれない内容を、作業ツリーへ戻すか。
    pub fn restored(&self) -> Restored {
        let paths = |args: &[String]| {
            let paths = args.iter().filter(|arg| !arg.starts_with('-'));
            Restored::Paths(paths.map(|path| resolve(&self.dir, path)).collect())
        };
        match self.verb {
            "stash" if !matches!(self.args.first().map(String::as_str), Some("list" | "show")) => Restored::Everything,
            "restore" => paths(self.args),
            "checkout" => match self.args.iter().position(|arg| arg == "--") {
                Some(at) => paths(&self.args[at..]),
                None => Restored::Nothing,
            },
            _ => Restored::Nothing,
        }
    }

    /// コミット済みの内容を作業ツリーへ書き出すか。
    pub fn checks_out_commits(&self) -> bool {
        match self.verb {
            "checkout" if self.args.iter().any(|arg| arg == "--") => false,
            "checkout" | "switch" => match self.created_branch() {
                Some((_, start)) => start.is_some_and(|start| start != "HEAD"),
                None => true,
            },
            "pull" | "merge" | "rebase" | "cherry-pick" | "revert" | "am" => true,
            "reset" => self.args.iter().any(|arg| arg == "--hard"),
            _ => false,
        }
    }

    pub fn makes_commits(&self) -> bool {
        matches!(
            self.verb,
            "commit" | "merge" | "rebase" | "cherry-pick" | "revert" | "am" | "pull"
        )
    }
}

/// `-o` と `-sSLo` のように、次の語が出力先になる curl のオプションか。
fn is_output_option(word: &str) -> bool {
    word == "--output" || word.starts_with('-') && !word.starts_with("--") && word.ends_with('o')
}

/// `FOO=bar time git ...` の、git より前にある語か。
fn is_prefix(word: &str) -> bool {
    const PREFIXES: [&str; 17] = [
        "!", "command", "do", "elif", "else", "env", "exec", "export", "if", "local", "nohup", "sudo", "then", "time",
        "until", "while", "{",
    ];
    assignment(word).is_some() || PREFIXES.contains(&word)
}

fn assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let valid = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some((name, value))
}

fn expand(word: &str, variables: &HashMap<String, String>) -> String {
    if !word.contains('$') {
        return word.to_string();
    }
    let home = crate::home().to_string_lossy().into_owned();
    let mut result = String::with_capacity(word.len());
    let mut rest = word;
    while let Some(at) = rest.find('$') {
        result.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let body = after.strip_prefix('{').unwrap_or(after);
        let braced = body.len() < after.len();
        let length = body
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(body.len());
        let value = match &body[..length] {
            "HOME" => Some(&home),
            name => variables.get(name),
        };
        let closed = !braced || body[length..].starts_with('}');
        match value {
            Some(value) if closed => {
                result.push_str(value);
                rest = &body[length + usize::from(braced)..];
            }
            _ => {
                result.push('$');
                rest = after;
            }
        }
    }
    result.push_str(rest);
    result
}

/// `..` を字面で解いた絶対パス。消えたフォルダも扱うので、ファイルシステムは見ない。
pub fn resolve(dir: &Path, path: &str) -> PathBuf {
    let joined = match path.strip_prefix('~') {
        Some("") => crate::home(),
        Some(rest) if rest.starts_with('/') => crate::home().join(&rest[1..]),
        _ => dir.join(path),
    };
    let mut resolved = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            part => resolved.push(part),
        }
    }
    resolved
}

/// 引用符とヒアドキュメントを考えて、コマンドごとの語に分ける。
/// 2 つ目の値は、サブシェルごとの、外側のサブシェルの番号。
fn split(text: &str) -> (Vec<RawStep>, Vec<usize>) {
    let mut steps: Vec<RawStep> = Vec::new();
    let mut parents = vec![0];
    let mut step = RawStep::default();
    let mut word: Option<String> = None;
    let mut is_target = false;
    // 本文は次の行から始まるので、どのコマンドのものかを覚えておく
    let mut heredocs: Vec<(usize, String)> = Vec::new();
    let mut chars = text.char_indices().peekable();

    macro_rules! end_word {
        () => {
            if let Some(word) = word.take() {
                if std::mem::take(&mut is_target) {
                    // `> /dev/null` はファイルへの書き込みではない
                    if !word.starts_with("/dev/") {
                        step.targets.push(word);
                    }
                } else {
                    step.words.push(word);
                }
            }
        };
    }
    macro_rules! end_step {
        () => {
            end_word!();
            let next = RawStep {
                pipeline: step.pipeline,
                scope: step.scope,
                ..Default::default()
            };
            let done = std::mem::replace(&mut step, next);
            if !done.words.is_empty() {
                steps.push(done);
            }
        };
    }

    while let Some((_, c)) = chars.next() {
        match c {
            '\'' => {
                let word = word.get_or_insert_default();
                word.extend(chars.by_ref().map(|(_, c)| c).take_while(|c| *c != '\''));
            }
            '"' => {
                let word = word.get_or_insert_default();
                while let Some((_, c)) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next().map(|(_, c)| c)),
                        c => word.push(c),
                    }
                }
            }
            '\\' => match chars.next() {
                Some((_, '\n')) | None => end_word!(),
                Some((_, c)) => word.get_or_insert_default().push(c),
            },
            '#' if word.is_none() => while chars.next_if(|(_, c)| *c != '\n').is_some() {},
            '<' => {
                end_word!();
                if chars.next_if(|(_, c)| *c == '<').is_none() {
                    continue;
                }
                // `<<<` の後ろは、ただの 1 語
                if chars.next_if(|(_, c)| *c == '<').is_some() {
                    continue;
                }
                chars.next_if(|(_, c)| *c == '-');
                while chars.next_if(|(_, c)| *c == ' ').is_some() {}
                let mut end = String::new();
                let in_word = |c: char| !c.is_whitespace() && !";&|<>()".contains(c);
                while let Some((_, c)) = chars.next_if(|(_, c)| in_word(*c)) {
                    if !matches!(c, '\'' | '"' | '\\') {
                        end.push(c);
                    }
                }
                heredocs.push((steps.len(), end));
            }
            '>' => {
                // `2>` の数字と `&>` の記号は引数ではない
                if word.as_ref().is_some_and(|w| matches!(w.as_str(), "1" | "2" | "&")) {
                    word = None;
                }
                end_word!();
                chars.next_if(|(_, c)| matches!(c, '>' | '|'));
                if chars.next_if(|(_, c)| *c == '&').is_some() {
                    while chars.next_if(|(_, c)| c.is_ascii_digit()).is_some() {}
                    continue;
                }
                is_target = true;
            }
            '&' if chars.peek().is_some_and(|(_, c)| *c == '>') => {
                end_word!();
                word = Some("&".to_string());
            }
            '\n' => {
                end_step!();
                step.pipeline += 1;
                for (owner, end) in heredocs.drain(..) {
                    let Some((start, _)) = chars.peek().copied() else {
                        break;
                    };
                    let mut length = 0;
                    for line in text[start..].split_inclusive('\n') {
                        length += line.len();
                        if line.trim() == end {
                            break;
                        }
                        if let Some(owner) = steps.get_mut(owner) {
                            owner.body.push_str(line);
                        }
                    }
                    while chars.next_if(|(at, _)| *at < start + length).is_some() {}
                }
            }
            '|' => {
                end_step!();
                if chars.next_if(|(_, c)| *c == '|').is_some() {
                    step.pipeline += 1;
                }
            }
            '(' => {
                end_step!();
                parents.push(step.scope);
                step.scope = parents.len() - 1;
            }
            ')' => {
                end_step!();
                step.scope = parents[step.scope];
            }
            ';' | '&' | '`' => {
                end_step!();
                step.pipeline += 1;
            }
            c if c.is_whitespace() => end_word!(),
            c => word.get_or_insert_default().push(c),
        }
    }
    end_step!();
    (steps, parents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(text: &str) -> Vec<Step> {
        parse(text, Path::new("/w/app"))
    }

    fn git_verbs(text: &str) -> Vec<String> {
        let steps = steps(text);
        let calls = steps.iter().filter_map(Step::git);
        calls
            .map(|call| format!("{}:{}", call.dir.display(), call.verb))
            .collect()
    }

    #[test]
    fn directory_follows_cd_variables_and_dash_c() {
        assert_eq!(git_verbs("cd ../next && git commit -m x"), ["/w/next:commit"]);
        assert_eq!(git_verbs("W=/w/wt; git -C $W status"), ["/w/wt:status"]);
        assert_eq!(git_verbs("git -C \"../b c\" -c a.b='x y' commit"), ["/w/b c:commit"]);
        assert_eq!(git_verbs("A=1 B=\"x y\" git commit"), ["/w/app:commit"]);
        assert_eq!(git_verbs("(cd sub && git pull) 2>&1 | tail"), ["/w/app/sub:pull"]);
        assert_eq!(git_verbs("out=$(git commit -m x)"), ["/w/app:commit"]);
        assert_eq!(
            git_verbs("(cd a; git log); (git show); cd b && (git diff)"),
            ["/w/app/a:log", "/w/app:show", "/w/app/b:diff"]
        );
    }

    #[test]
    fn prose_and_heredoc_bodies_are_not_commands() {
        assert!(git_verbs("codex exec 'review; git commit is not run'").is_empty());
        assert!(git_verbs("cat > a.txt <<'EOF'\ngit commit\nEOF").is_empty());
        assert_eq!(
            git_verbs("cat > m.txt <<'EOF'\nit's text\nEOF\ncd ../n && git commit -F m.txt"),
            ["/w/n:commit"]
        );
    }

    #[test]
    fn read_only_needs_every_part_to_be_known() {
        let read_only = |text: &str| steps(text).iter().all(Step::is_read_only);
        assert!(read_only("git status --short 2>/dev/null | head -3"));
        assert!(read_only("grep -F x lib.rs <<'EOF'\npython3 edit.py\nEOF"));
        assert!(read_only("ls 2>&1"));
        assert!(read_only("curl -sS https://example.com"));
        assert!(!read_only("curl -sSLo a.tar https://example.com"));
        assert!(!read_only("cat a > b"));
        assert!(!read_only("sed -i '' s/a/b/ lib.rs"));
        assert!(!read_only("git status; python3 edit.py"));
    }

    #[test]
    fn removed_paths_are_absolute_and_mv_keeps_its_target() {
        let removed = |text: &str| -> Vec<PathBuf> { steps(text).iter().flat_map(Step::removed_paths).collect() };
        assert_eq!(removed("cd a && rm -f b.rs"), [Path::new("/w/app/a/b.rs")]);
        assert_eq!(removed("git mv old.rs new.rs"), [Path::new("/w/app/old.rs")]);
        assert_eq!(removed("rm /tmp/x/b.rs"), [Path::new("/tmp/x/b.rs")]);
        assert!(removed("cat b.rs").is_empty());
        assert!(removed("git rm --cached -n b.rs").is_empty());
    }

    #[test]
    fn body_and_targets_belong_to_their_own_command() {
        // Arrange
        let text = "cat <<'EOF' | tee a.rs > /dev/null\nfn a() {}\nEOF\nprintf x > b.rs; cat c.rs";

        // Act
        let steps = steps(text);

        // Assert
        assert_eq!(steps[0].body, "fn a() {}\n");
        assert_eq!(steps[0].pipeline, steps[1].pipeline);
        assert!(steps[1].targets.is_empty());
        assert_eq!(steps[2].written_paths().collect::<Vec<_>>(), [Path::new("/w/app/b.rs")]);
        assert_ne!(steps[2].pipeline, steps[3].pipeline);
        assert!(steps[3].is_read_only());
    }

    #[test]
    fn checkouts_are_told_from_edits() {
        let checks_out = |text: &str| {
            let steps = steps(text);
            let mut calls = steps.iter().filter_map(Step::git);
            calls.any(|call| call.checks_out_commits())
        };
        assert!(checks_out("git checkout feature/x"));
        assert!(checks_out("git switch -c another main"));
        assert!(!checks_out("git checkout main -- a.rs"));
        assert!(!checks_out("git switch -qc feature/x && python3 edit.py"));
        assert!(!checks_out("git commit -m 'fix merge bug'"));
        assert!(!checks_out("git merge-base main HEAD"));
    }

    #[test]
    fn restored_paths_do_not_cover_other_files() {
        let restored = |text: &str| steps(text)[0].git().unwrap().restored();
        assert_eq!(restored("git stash pop"), Restored::Everything);
        assert_eq!(restored("git stash list"), Restored::Nothing);
        for text in ["git restore --source=main src", "git checkout main -- src"] {
            let restored = restored(text);
            assert!(restored.contains(Path::new("/w/app/src/a.rs")), "{text}");
            assert!(!restored.contains(Path::new("/w/app/tests/a.rs")), "{text}");
        }
    }

    #[test]
    fn may_write_follows_the_target_of_a_known_program() {
        let may_write = |text: &str| {
            let path = Path::new("/w/app/src/a.rs");
            steps(text).iter().any(|step| step.may_write(path))
        };
        assert!(may_write("cargo fmt"));
        assert!(may_write("curl -so src/a.rs http://localhost"));
        assert!(!may_write("curl -so /tmp/a.html http://localhost && git status"));
        assert!(may_write("python3 -c \"open('src/a.rs','w')\""));
        assert!(!may_write("python3 -c \"print(1)\""));
    }

    #[test]
    fn created_branch_and_worktree_are_read_from_arguments() {
        let list = steps("git worktree add -b feature/x ../wt origin/main; git branch -D old");
        let calls: Vec<_> = list.iter().filter_map(Step::git).collect();
        assert_eq!(calls[0].created_branch(), Some(("feature/x", None)));
        assert_eq!(calls[0].added_worktree(), Some(PathBuf::from("/w/wt")));
        assert_eq!(calls[1].created_branch(), None);
        let list = steps("git switch -qc feature/y origin/main; git branch -m old feature/z");
        let calls: Vec<_> = list.iter().filter_map(Step::git).collect();
        assert_eq!(calls[0].created_branch(), Some(("feature/y", Some("origin/main"))));
        assert_eq!(calls[1].renamed_branch(), Some("feature/z"));
    }

    #[test]
    fn broken_text_does_not_panic() {
        for text in [
            "",
            "'",
            "\"",
            "echo \\",
            "a <<",
            "a <<EOF\n",
            "日本語 > ",
            "${",
            "$",
            "x &> y",
            "cd",
            "git -C",
            "git worktree add",
            "git branch",
        ] {
            for step in steps(text) {
                step.git()
                    .map(|call| (call.created_branch().is_some(), call.added_worktree()));
                step.removed_paths();
                step.is_read_only();
            }
        }
    }
}
