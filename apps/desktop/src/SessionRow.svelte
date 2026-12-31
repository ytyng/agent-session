<script lang="ts">
  import type { Session } from './api';
  import { exact, when } from './format';

  let { session, reasons = [], share = 0 }: { session: Session; reasons?: string[]; share?: number } = $props();

  let copied = $state<'yes' | 'failed' | null>(null);
  const command = $derived(session.cd + session.resume);
  const agent = $derived(session.agent === 'claude' ? 'Claude Code' : 'Codex');

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      copied = 'yes';
    } catch {
      copied = 'failed';
    }
    setTimeout(() => (copied = null), 1500);
  }
</script>

<li>
  <div class="main">
    <div class="title">{session.title ?? '(no title)'}</div>
    <div class="meta">
      <span class={session.agent}>{agent}{session.non_interactive ? ' (script)' : ''}</span>
      {#if session.last_ms}<span title={exact(session.last_ms)}>{when(session.last_ms)}</span>{/if}
      {#if session.folder}<span>{session.folder}</span>{/if}
    </div>
    {#if reasons.length}
      <div class="reasons">
        {#if share > 0}<meter value={share} aria-label="Part of the changed lines"></meter>{/if}
        {reasons.join(', ')}
      </div>
    {/if}
    {#if session.running_pid}
      <div class="warn">Still running (pid {session.running_pid}): use its window instead of resuming</div>
    {/if}
    {#if session.folder && !session.folder_exists}
      <div class="warn">Its folder is gone, so the command resumes in the current folder</div>
    {/if}
  </div>
  <button onclick={copy} title={command}>
    {copied === 'yes' ? 'Copied' : copied === 'failed' ? 'Copy failed' : 'Copy resume command'}
  </button>
</li>

<style>
  li {
    display: flex;
    gap: 16px;
    align-items: center;
    padding: 8px 12px;
    border-top: 1px solid var(--line);
  }
  li:first-child {
    border-top: 0;
  }
  .main {
    flex: 1;
    min-width: 0;
  }
  .title {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 0 12px;
    color: var(--muted);
  }
  .claude {
    color: var(--claude);
  }
  .codex {
    color: var(--codex);
  }
  .reasons {
    color: var(--good);
  }
  .warn {
    color: var(--warn);
  }
  meter {
    width: 80px;
    height: 10px;
    vertical-align: middle;
    margin-right: 4px;
  }
  button {
    flex: none;
    width: 180px;
    white-space: nowrap;
  }
</style>
