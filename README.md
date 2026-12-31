# agent-session

Tools for finding sessions of Claude Code and Codex from the logs they leave on this machine.

| Command | What it does |
|---|---|
| `agent-session-cwd` | The sessions of a folder, and which session made the unfinished work in its Git repository |

Runs on macOS. The logs are read only; nothing is sent anywhere.

## agent-session-cwd

```
agent-session-cwd [PATH] [-n LIMIT] [--all]
agent-session-cwd --gui [PATH]
```

It prints two parts:

1. **Unfinished work**, only in a Git repository: uncommitted changes, feature branches and worktrees, each with the
   sessions that made it. Useful after a restart, when you no longer know which session was working on what.
2. **Sessions started in the folder** or below it, the latest first. Without `--all`, the 10 latest ones, without the
   ones started by a script (`claude -p`, `codex exec`).

Each session comes with the command that resumes it.

- `PATH`: the folder. The current one by default
- `-n`: sessions to show for each piece of unfinished work. By default 3, without the ones that wrote only a small part
- `--gui`: the same in a window, with a filter and a button that copies the resume command

| Text | Meaning |
|---|---|
| `wrote N of M changed lines` | Of the M lines in the current diff, the session wrote N |
| `edited N files with no comparable text` | Binary files or files with only short lines: they cannot be compared by line, but the edit is in the log |
| `last to save N files` | The file was saved while a command of the session was running |
| `made N of M commits` | The time or the hash of the commit matches a command of the session |
| `created the branch` / `created the worktree` | The session made the branch or the worktree |
| `was open here, no edits found` | It only had the folder or the branch open |
| `still running` | It is open now. Use its terminal instead of resuming |

Colors are off in a pipe or a file. `NO_COLOR=1` turns them off, `CLICOLOR_FORCE=1` turns them on in a pipe.

### What it cannot know

- Changes made by hand or by tools such as `next dev`
- Sessions whose log is gone. Claude Code deletes old logs by itself
- Lines that were reformatted or rewritten a lot afterwards, because lines are matched by their text
- Which of several sessions running at the same time did something, when only the time tells. Then nobody gets it
- Whether a Codex session is still running
- In the list: sessions started elsewhere that moved into the folder later

## Install

```
./deploy.sh
```

Builds everything, puts `agent-session-cwd` into `~/home-files/bin` (`BIN_DIR` changes it) and `Agent Session.app` into
`~/Applications`. It needs Rust, Node.js and pnpm.
