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
  running: { pid: number; status: string | null } | null;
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

export type Hit = { session: Session; snippet: string | null };
export type Match = { session: Session; reason: string };
export type Turn = { question: string; reply: string };
export type Agent = Session['agent'];

export const agentName = (agent: Agent) => (agent === 'claude' ? 'Claude Code' : 'Codex');

export const view = () => invoke<'cwd' | 'local'>('view');
export const search = (query: string) => invoke<Hit[]>('search', { query });
/** Resolves to a sentence that says how far it got. */
export const switchTo = (session: Session) => invoke<string>('switch_to', { agent: session.agent, id: session.id });
export const resume = (session: Session) => invoke<void>('resume', { agent: session.agent, id: session.id });
export const agents = () => invoke<Agent[]>('agents');
export const ask = (agent: Agent, history: Turn[], question: string) =>
  invoke<{ reply: string; results: Match[] }>('ask_agent', { agent, history, question });

export const folder = () => invoke<string>('folder');
export const sessions = () => invoke<Session[]>('sessions');
/** null outside a Git repository. */
export const work = () => invoke<Work | null>('unfinished_work');
