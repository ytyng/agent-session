<script lang="ts">
  import type { Item } from './api';
  import { count, exact, when } from './format';
  import SessionRow from './SessionRow.svelte';

  let { item }: { item: Item } = $props();

  const MAX_FILES = 8;
  const MAX_SESSIONS = 3;
  let showAll = $state(false);

  const title = $derived(
    {
      changes: `Uncommitted changes: ${count(item.files.length, 'file')}`,
      branch: `Branch ${item.branch}`,
      detached: 'Commits on a detached HEAD',
      worktree: 'Worktree',
    }[item.kind],
  );
  const main = $derived(item.sessions.filter((author) => !author.is_minor).slice(0, MAX_SESSIONS));
  const shown = $derived(showAll ? item.sessions : main);
</script>

<article>
  <header>
    <h3>{title}</h3>
    <div class="note">
      {#if item.commits}<span>{count(item.commits, 'commit')}</span>{/if}
      {#if item.folder}
        <span>{item.folder}{item.kind === 'branch' ? '' : ` [${item.branch ?? 'detached HEAD'}]`}</span>
      {/if}
      {#if item.last_change_ms}
        <span title={exact(item.last_change_ms)}>last change {when(item.last_change_ms)}</span>
      {/if}
      {#if item.upstream_gone}<span class="warn">remote branch is gone (probably merged)</span>{/if}
      {#if !item.folder_exists}<span class="warn">the folder is gone; `git worktree prune` removes it</span>{/if}
    </div>
    {#if item.files.length}
      <div class="files">
        {#each item.files.slice(0, MAX_FILES) as file (file.path)}
          <div><b>{file.status}</b> {file.path}</div>
        {/each}
        {#if item.files.length > MAX_FILES}<div>… {item.files.length - MAX_FILES} more</div>{/if}
      </div>
    {/if}
  </header>
  {#if !item.sessions.length}
    <p>No session found. It may be manual work, or the log may be deleted already.</p>
  {:else}
    {#if !item.is_known}<p>No session is known to have made this. These only had it open:</p>{/if}
    <ul>
      {#each shown as author (author.id)}
        {#if author.session}
          <SessionRow session={author.session} reasons={author.reasons} share={author.share} />
        {:else}
          <li class="gone">{author.id}: {author.reasons.join(', ')}. Its main log is gone, so it cannot be resumed.</li>
        {/if}
      {/each}
    </ul>
    {#if item.sessions.length > main.length}
      <button onclick={() => (showAll = !showAll)}>
        {showAll ? 'Show fewer' : `Show ${item.sessions.length - main.length} more`}
      </button>
    {/if}
  {/if}
</article>

<style>
  article {
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 8px;
    margin-bottom: 12px;
  }
  header,
  p,
  .gone {
    padding: 8px 12px;
    margin: 0;
  }
  h3 {
    margin: 0;
    font-size: 14px;
  }
  .note {
    display: flex;
    flex-wrap: wrap;
    gap: 0 12px;
    color: var(--muted);
  }
  .warn,
  p {
    color: var(--warn);
  }
  .files {
    font: 12px/1.6 ui-monospace, monospace;
    overflow-wrap: anywhere;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--line);
  }
  article > button {
    margin: 0 12px 10px;
  }
</style>
