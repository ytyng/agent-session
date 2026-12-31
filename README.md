# agent-session

Tools for finding sessions of Claude Code and Codex from the logs they leave on this machine.

| Command | What it does |
|---|---|
| `agent-session-cwd` | The sessions of a folder, and which session made the unfinished work in its Git repository |
| `agent-session-local` | All sessions of this Mac, running and past: search them, ask an agent to find one, switch to one |

Runs on macOS. The logs are only read. Nothing is sent anywhere, except by `agent-session-local --ask`.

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
- `--gui`: the same in a window, with a filter and buttons to switch to a session or to resume it

| Text | Meaning |
|---|---|
| `wrote N of M changed lines` | Of the M lines in the current diff, the session wrote N |
| `edited N files with no comparable text` | Binary files or files with only short lines: they cannot be compared by line, but the edit is in the log |
| `last to save N files` | The file was saved while a command of the session was running |
| `made N of M commits` | The time or the hash of the commit matches a command of the session |
| `created the branch` / `created the worktree` | The session made the branch or the worktree |
| `was open here, no edits found` | It only had the folder or the branch open |
| `running` | It is open now. The command switches to it instead of resuming |

Colors are off in a pipe or a file. `NO_COLOR=1` turns them off, `CLICOLOR_FORCE=1` turns them on in a pipe.

### What it cannot know

- Changes made by hand or by tools such as `next dev`
- Sessions whose log is gone. Claude Code deletes old logs by itself
- Lines that were reformatted or rewritten a lot afterwards, because lines are matched by their text
- Which of several sessions running at the same time did something, when only the time tells. Then nobody gets it
- In the list: sessions started elsewhere that moved into the folder later

## agent-session-local

```
agent-session-local [WORDS]... [--running] [--all]
agent-session-local --ask QUESTION [--agent claude|codex]
agent-session-local --switch ID
agent-session-local --gui
```

- `WORDS`: only the sessions that have every word in the title, the folder or the conversation. Tool calls and their
  output are not searched
- `--running` / `--all`: only the running ones / also old ones and the ones started by a script
- `--ask`: find a session with a question in plain words
- `--switch`: bring a running session to the front, or resume a past one in this terminal. The start of the id is enough
- `--gui`: all of this in a window. A past session is resumed in a new Terminal window

A session of `claude -p` counts as started by a script while it has only one message of a person. Apps such as Beckwell
start `claude` the same way.

### How far `--switch` gets

| The session runs in | What happens |
|---|---|
| Orca | Its tab is shown |
| Terminal, iTerm | Its tab is shown. macOS asks once for the permission to control the app |
| VS Code | The window of its folder comes to the front, not the terminal in it. When no window has the folder open, VS Code opens one |
| Other apps (Beckwell, Claude) | Only the app comes to the front: they have no way to name a session from outside |

### What `--ask` sends

It runs the `claude` or `codex` installed here with the account that is signed in there, so it uses the subscription.
API keys in the environment are not passed on. The agent has no tools and does not read the user's settings.

It gets the titles, folders and first messages of the latest 400 sessions, and once, when it asks for a search, short
parts of the conversations that match. **This includes sessions of the other agent**: text from Codex goes to Anthropic
when Claude Code answers, and the other way round.

## Install

Download the dmg from [Releases](https://github.com/ytyng/agent-session/releases) and put `Agent Session.app` into
`/Applications`. The command line tools are inside it; link them into a folder of your `PATH`:

```
ln -s "/Applications/Agent Session.app/Contents/MacOS/agent-session-"{cwd,local} /usr/local/bin/
```

Or build it yourself, with Rust, Node.js and pnpm. This puts the commands into `~/home-files/bin` (`BIN_DIR` changes it)
and the app into `~/Applications`:

```
BIN_DIR=~/bin ./deploy.sh
```

## License

MIT. The licenses of the bundled libraries are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
