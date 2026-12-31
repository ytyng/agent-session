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
  const scripts = $derived((sessions ?? []).filter((session) => session.non_interactive && !session.running).length);
  const shown = $derived.by(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return (sessions ?? []).filter((session) => {
      if (session.non_interactive && !session.running && !withScripts) return false;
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
    <section><h2>Unfinished work</h2><p class="quiet">Reading the logs…</p></section>
  {:else if work}
    <section>
      <h2>Unfinished work</h2>
      {#each work.items as item, index (index)}
        <WorkItem {item} />
      {:else}
        <p class="quiet">No uncommitted changes, feature branches or extra worktrees.</p>
      {/each}
      {#if work.empty_branches.length}
        <p class="quiet">Branches with nothing of their own (merged or empty): {work.empty_branches.join(', ')}</p>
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
      <p class="quiet">Reading the logs…</p>
    {:else if shown.length}
      <ul class="list">
        {#each shown as session (session.agent + session.id)}<SessionRow {session} />{/each}
      </ul>
    {:else}
      <p class="quiet">No session found.</p>
    {/if}
  </section>
</main>

<style>
  input[type='search'] {
    flex: 1;
    min-width: 160px;
    max-width: 320px;
  }
</style>
