# agent-session

What the tools do and how to read the output is in README.md.

## Layout

| Path | Role |
|---|---|
| `crates/agent-session-core` | Everything that reads logs or Git. No output, no window |
| `crates/agent-session-cli` | The command line tools, one `[[bin]]` for each. `--gui` starts the desktop app (`src/gui.rs`) |
| `apps/desktop` | The desktop app (Tauri 2 + Svelte 5). Its first argument is the view (`cwd`), the rest belongs to the view |

In the core:

| File | Role |
|---|---|
| `conversation.rs` | Reads what the person and the agent said, without tool calls |
| `search.rs` | Finds sessions by words |
| `ask.rs` | Finds sessions with a question, through the local `claude` or `codex` |
| `switch.rs` | Brings a running session to the front, or resumes a past one in Terminal |
| `list.rs` | Lists the sessions of a folder. `Summary` is what every tool shows of a session |
| `work.rs` | Runs the search for the authors of unfinished work. `Report` is for the CLI, `View` is the same for the window |
| `git.rs` | Collects the unfinished work (diffs, branches, worktrees) from Git |
| `claude.rs` / `codex.rs` | Read the logs of each agent into a common `Trace` |
| `shell.rs` | Splits the shell commands in the logs into folders and arguments |
| `trace.rs` | The type `Trace`, and the filter for the lines of a log |
| `session.rs` | Joins the logs of subagents to their conversation |
| `evidence.rs` | Matches work with sessions and sorts them by the strength of the evidence |

`apps/desktop/src/api.ts` repeats the shapes of `Summary` and `View` by hand. Change both together.

`agent-session-remote` (sessions of remote hosts) is planned as one more binary on the same core and one more view of the
same app.

## The logs

Both formats are private and can change with an update of the agent.

- Claude Code: `~/.claude/projects/<cwd with symbols as ->/<session>.jsonl` and `<session>/subagents/*.jsonl`
  - Edits by Bash are in `toolUseResult.bashEditDiff`, commits in `toolUseResult.gitOperation`
  - `~/.claude/sessions/*.json` has the open sessions and their pid
- Codex (keeps the log of an open session open, which is how a running one is found): `~/.codex/sessions/**/rollout-*.jsonl` (old ones `.jsonl.zst`) and `archived_sessions/`
  - Edits are `FileChange` of `item_completed`, shell commands are `CommandExecution`

`CLAUDE_CONFIG_DIR` / `CODEX_HOME` are used when set.

## Easy to get wrong

- Many sessions only had the folder open for a review. The same cwd or branch name is not evidence of work
- Do not judge a command by a substring: text in a prompt or a heredoc looks like a command. Go through `shell.rs`
- The owner of a line, commit or save is decided by comparing the claims of all sessions. When it stays unclear, nobody
  gets it
- A missing `bashEditDiff` does not mean that no file changed
- The `bashEditDiff` of `git checkout` or `stash pop` has lines that other sessions wrote (`Source::Mixed`,
  `restores_content`)
- An operation without a result is the last work before a restart: keep it. Drop the ones that were refused
- Creating a branch is not evidence of writing its uncommitted changes (`created_branch`)
- The log folder name of Claude Code writes `/`, `.` and `-` the same way, so compare the cwd in the log as well

## Rules

- The agent in `ask.rs` reads text that anyone can have written into a conversation. Keep it without tools, settings,
  hooks and MCP servers
- The page names a session by its id. Do not add a command that takes a shell command or a path from the page
- `git.rs` must not run commands from the settings of a repository (`repository_filters`, `core.fsmonitor`,
  `log.showSignature`). The diff of a parent must not look into a submodule: Git would use the filters in the settings of
  the submodule. `uncommitted` goes into each one by itself

## Commands

```
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
pnpm -C apps/desktop check
```

After a change in how work is matched, confirm the result on a real repository by hand with `git reflog` and the times
in the logs.

Dependencies must be at least 7 days old, also the indirect ones in `Cargo.lock`. Keep `@tauri-apps/api` and
`@tauri-apps/cli` on the minor version of the `tauri` crate: `tauri build` refuses a mismatch.

New comments and documents are in English. Comments that came with the original code are still in Japanese.

## Release

The version in `[workspace.package]` of `Cargo.toml` is the only one. When a version that is not released yet reaches
`main`, `.github/workflows/release.yml` tests, builds, signs, notarizes and publishes it. `scripts/release.sh
[patch|minor|major]` raises it and pushes. A push with a released version builds nothing, so raise the version to ship a
fix. Do not create the tag by hand.

- Repository secrets: `APPLE_CERTIFICATE` (base64 of the .p12), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`,
  `APPLE_ID`, `APPLE_PASSWORD` (app-specific), `APPLE_TEAM_ID`
- The released app has the command line tools in `Contents/MacOS` (`tauri.release.conf.json`)
- `scripts/build-app.sh` runs the code of all dependencies, so it stays in a job without secrets; `scripts/sign-app.sh`
  uses only macOS tools
- After a change of the dependencies run `scripts/generate-third-party-notices.sh` and commit the result
- actionlint does not know `concurrency.queue`; it is valid
- macOS only: the core uses Unix calls, `ps` and `lsof`
