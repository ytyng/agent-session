import { invoke } from '@tauri-apps/api/core';

// The same shapes as `list::Summary` and `work::View` in agent-session-core.
export type Session = {
  agent: 'claude' | 'codex';
  id: string;
  title: string | null;
  folder: string | null;
  folder_exists: boolean;
  last_ms: number | null;
  non_interactive: boolean;
  running_pid: number | null;
  cd: string;
  resume: string;
};

export type Author = {
  id: string;
  session: Session | null;
  reasons: string[];
  share: number;
  is_minor: boolean;
};

export type Item = {
  kind: 'changes' | 'branch' | 'detached' | 'worktree';
  branch: string | null;
  folder: string | null;
  folder_exists: boolean;
  upstream_gone: boolean;
  commits: number;
  files: { status: string; path: string }[];
  last_change_ms: number | null;
  is_known: boolean;
  sessions: Author[];
};

export type Work = { root: string; default_branch: string; items: Item[]; empty_branches: string[] };

export const folder = () => invoke<string>('folder');
export const sessions = () => invoke<Session[]>('sessions');
/** null outside a Git repository. */
export const work = () => invoke<Work | null>('unfinished_work');
