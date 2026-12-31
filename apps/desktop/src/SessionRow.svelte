<script lang="ts">
  import { agentName, resume, switchTo, type Session } from './api';
  import { exact, when } from './format';

  let {
    session,
    reasons = [],
    share = 0,
    note = null,
  }: { session: Session; reasons?: string[]; share?: number; note?: string | null } = $props();

  let message = $state<{ text: string; isError: boolean } | null>(null);
  let isBusy = $state(false);
  const command = $derived(session.cd + session.resume);

  async function act(work: () => Promise<string>) {
    isBusy = true;
    message = null;
    try {
      message = { text: await work(), isError: false };
    } catch (error) {
      message = { text: String(error), isError: true };
    }
    isBusy = false;
  }

  const open = () =>
    act(async () => {
      if (session.running) return switchTo(session);
      await resume(session);
      return 'Resumed in a new Terminal window';
    });

  const copy = () =>
    act(async () => {
      await navigator.clipboard.writeText(command);
      return 'Copied the resume command';
    });
</script>

<li>
  <div class="main">
    <div class="title">{session.title ?? '(no title)'}</div>
    <div class="meta">
      {#if session.running}<span class="running">● running{session.running.status ? `, ${session.running.status}` : ''}</span>{/if}
      <span class={session.agent}>{agentName(session.agent)}{session.non_interactive ? ' (script)' : ''}</span>
      {#if session.last_ms}<span title={exact(session.last_ms)}>{when(session.last_ms)}</span>{/if}
      {#if session.folder}<span>{session.folder}</span>{/if}
    </div>
    {#if note}<div class="snippet">{note}</div>{/if}
    {#if reasons.length}
      <div class="reasons">
        {#if share > 0}<meter value={share} aria-label="Part of the changed lines"></meter>{/if}
        {reasons.join(', ')}
      </div>
    {/if}
    {#if session.folder && !session.folder_exists}
      <div class="warn">Its folder is gone, so it resumes in another one</div>
    {/if}
    {#if message}<div class={message.isError ? 'warn' : 'reasons'} role="status">{message.text}</div>{/if}
  </div>
  <div class="actions">
    <button onclick={open} disabled={isBusy}>{session.running ? 'Switch to it' : 'Resume in Terminal'}</button>
    {#if !session.running}<button onclick={copy} disabled={isBusy} title={command}>Copy command</button>{/if}
  </div>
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
  .running {
    color: var(--good);
    font-weight: 600;
  }
  .snippet {
    overflow-wrap: anywhere;
  }
  .actions {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  button {
    white-space: nowrap;
  }
</style>
