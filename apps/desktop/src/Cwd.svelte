<script lang="ts">
  import * as api from './api';
  import SessionRow from './SessionRow.svelte';
  import WorkItem from './WorkItem.svelte';

  let folder = $state('');
  let sessions = $state<api.Session[] | null>(null);
  let work = $state<api.Work | null>(null);
  let workState = $state<'loading' | 'done'>('loading');
  let errors = $state<string[]>([]);
  let query = $state('');
  let withScripts = $state(false);

  const isLoading = $derived(sessions === null || workState === 'loading');
  const scripts = $derived((sessions ?? []).filter((session) => session.non_interactive).length);
  const shown = $derived.by(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return (sessions ?? []).filter((session) => {
      if (session.non_interactive && !withScripts) return false;
      const text = `${session.title ?? ''} ${session.folder ?? ''} ${session.agent} ${session.id}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  });

  function load() {
    errors = [];
    sessions = null;
    work = null;
    workState = 'loading';
    const fail = (what: string) => (error: unknown) => {
      errors.push(`${what}: ${error}`);
    };
    api.folder().then((path) => (folder = path), fail('Folder'));
    api
      .sessions()
      .then((found) => (sessions = found), fail('Sessions'))
      .finally(() => (sessions ??= []));
    // The two are separate so that the list does not wait for this slower one.
    api
      .work()
      .then((found) => (work = found), fail('Unfinished work'))
      .finally(() => (workState = 'done'));
  }
  load();

  function onkeydown(event: KeyboardEvent) {
    if (event.metaKey && event.key === 'r') {
      event.preventDefault();
      if (!isLoading) load();
    }
  }
</script>

<svelte:window {onkeydown} />

<div class="top">
  <h1>{folder}</h1>
  <button onclick={load} disabled={isLoading}>{isLoading ? 'Loading…' : 'Reload'}</button>
</div>

<main>
  {#each errors as error (error)}<p class="error" role="alert">{error}</p>{/each}

  {#if workState === 'loading'}
    <section><h2>Unfinished work</h2><p>Reading the logs…</p></section>
  {:else if work}
    <section>
      <h2>Unfinished work</h2>
      {#each work.items as item, index (index)}
        <WorkItem {item} />
      {:else}
        <p>No uncommitted changes, feature branches or extra worktrees.</p>
      {/each}
      {#if work.empty_branches.length}
        <p>Branches with nothing of their own (merged or empty): {work.empty_branches.join(', ')}</p>
      {/if}
    </section>
  {/if}

  <section>
    <div class="bar">
      <h2>Sessions started here</h2>
      <input type="search" placeholder="Filter by title or folder" aria-label="Filter sessions" bind:value={query} />
      {#if scripts}
        <label><input type="checkbox" bind:checked={withScripts} /> Started by a script ({scripts})</label>
      {/if}
    </div>
    {#if sessions === null}
      <p>Reading the logs…</p>
    {:else if shown.length}
      <ul>
        {#each shown as session (session.agent + session.id)}<SessionRow {session} />{/each}
      </ul>
    {:else}
      <p>No session found.</p>
    {/if}
  </section>
</main>

<style>
  .top {
    position: sticky;
    top: 0;
    z-index: 1;
    display: flex;
    gap: 16px;
    align-items: center;
    justify-content: space-between;
    padding: 10px 20px;
    background: var(--bg);
    border-bottom: 1px solid var(--line);
  }
  h1 {
    margin: 0;
    font-size: 15px;
    overflow-wrap: anywhere;
  }
  h2 {
    margin: 0;
    font-size: 13px;
    color: var(--muted);
  }
  main {
    padding: 0 20px 20px;
  }
  section {
    margin-top: 18px;
  }
  section > h2,
  .bar {
    margin-bottom: 8px;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 12px;
    align-items: center;
  }
  input[type='search'] {
    flex: 1;
    min-width: 160px;
    max-width: 320px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 8px;
  }
  p {
    margin: 0;
    color: var(--muted);
  }
  .error {
    margin-top: 14px;
    color: var(--warn);
  }
</style>
