<script lang="ts">
  import * as api from './api';
  import SessionRow from './SessionRow.svelte';

  const PAGE = 50;

  let sessions = $state<api.Session[] | null>(null);
  let hits = $state<api.Hit[] | null>(null);
  let error = $state('');
  let query = $state('');
  let isSearching = $state(false);
  let onlyRunning = $state(false);
  let withScripts = $state(false);
  let limit = $state(PAGE);

  let agents = $state<api.Agent[]>([]);
  let agent = $state<api.Agent>('claude');
  let question = $state('');
  let isAsking = $state(false);
  let chat = $state<(api.Turn & { results: api.Match[]; isError: boolean })[]>([]);
  let asked = $state('');

  const isShown = (session: api.Session) =>
    (withScripts || !session.non_interactive || session.running !== null) && (!onlyRunning || session.running !== null);
  const all = $derived(hits ?? (sessions ?? []).map((session) => ({ session, snippet: null })));
  const shown = $derived(all.filter((hit) => isShown(hit.session)));
  // Running ones first, the latest first within each group
  const sorted = $derived([
    ...shown.filter((hit) => hit.session.running),
    ...shown.filter((hit) => !hit.session.running),
  ]);

  async function load() {
    error = '';
    sessions = null;
    try {
      sessions = await api.sessions();
      if (query.trim()) await search();
    } catch (reason) {
      error = String(reason);
      sessions = [];
    }
  }
  load();
  api.agents().then((found) => {
    agents = found;
    if (found.length) agent = found[0];
  });

  let latest = 0;
  async function search() {
    const number = ++latest;
    limit = PAGE;
    if (!query.trim()) {
      hits = null;
      isSearching = false;
      return;
    }
    isSearching = true;
    try {
      const found = await api.search(query);
      // An answer to an older query can come after the one to a newer
      if (number === latest) hits = found;
    } catch (reason) {
      if (number === latest) error = String(reason);
    }
    if (number === latest) isSearching = false;
  }

  let timer: ReturnType<typeof setTimeout>;
  function oninput() {
    clearTimeout(timer);
    timer = setTimeout(search, 300);
  }

  async function ask(event: SubmitEvent) {
    event.preventDefault();
    if (!question.trim() || isAsking) return;
    asked = question;
    question = '';
    isAsking = true;
    const history = chat.filter((turn) => !turn.isError).map(({ question, reply }) => ({ question, reply }));
    try {
      const answer = await api.ask(agent, history, asked);
      chat.push({ question: asked, ...answer, isError: false });
    } catch (reason) {
      chat.push({ question: asked, reply: String(reason), results: [], isError: true });
    }
    isAsking = false;
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.metaKey && event.key === 'r') {
      event.preventDefault();
      if (sessions) load();
    }
  }
</script>

<svelte:window {onkeydown} />

<div class="top">
  <h1>Sessions on this Mac</h1>
  <button onclick={load} disabled={!sessions}>{sessions ? 'Reload' : 'Loading…'}</button>
</div>

<main>
  {#if agents.length}
    <section>
      <div class="bar">
        <h2>Ask</h2>
        <select bind:value={agent} aria-label="Agent" disabled={isAsking}>
          {#each agents as name (name)}<option value={name}>{api.agentName(name)}</option>{/each}
        </select>
        {#if chat.length}<button onclick={() => (chat = [])} disabled={isAsking}>New chat</button>{/if}
      </div>
      {#each chat as turn, index (index)}
        <p class="question">{turn.question}</p>
        <p class={turn.isError ? 'error' : 'reply'}>{turn.reply}</p>
        {#if turn.results.length}
          <ul class="list">
            {#each turn.results as found (found.session.agent + found.session.id)}
              <SessionRow session={found.session} note={found.reason} />
            {/each}
          </ul>
        {/if}
      {/each}
      {#if isAsking}
        <p class="question">{asked}</p>
        <p class="quiet" role="status">{api.agentName(agent)} is looking… this takes 10 to 30 seconds</p>
      {/if}
      <form onsubmit={ask}>
        <input
          placeholder="Which session did I use to change the invoice layout last week?"
          aria-label="Question"
          bind:value={question}
          disabled={isAsking || !sessions}
        />
        <button disabled={isAsking || !sessions || !question.trim()}>Ask</button>
      </form>
      <p class="quiet small">
        Uses your {api.agentName(agent)} subscription. It receives titles, folders and parts of the conversations of both
        agents.
      </p>
    </section>
  {/if}

  <section>
    <div class="bar">
      <h2>Sessions</h2>
      <input
        type="search"
        placeholder="Search titles, folders and conversations"
        aria-label="Search sessions"
        bind:value={query}
        {oninput}
      />
      <label><input type="checkbox" bind:checked={onlyRunning} /> Running</label>
      <label><input type="checkbox" bind:checked={withScripts} /> Started by a script</label>
      <span class="quiet" role="status">{isSearching ? 'Searching…' : sessions ? `${shown.length} found` : ''}</span>
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if !sessions}
      <p class="quiet">Reading the logs…</p>
    {:else if sorted.length}
      <ul class="list">
        {#each sorted.slice(0, limit) as hit (hit.session.agent + hit.session.id)}
          <SessionRow session={hit.session} note={hit.snippet} />
        {/each}
      </ul>
      {#if sorted.length > limit}
        <button class="more" onclick={() => (limit += PAGE)}>Show {Math.min(PAGE, sorted.length - limit)} more</button>
      {/if}
    {:else}
      <p class="quiet">No session found.</p>
    {/if}
  </section>
</main>

<style>
  input[type='search'] {
    flex: 1;
    min-width: 200px;
    max-width: 420px;
  }
  select {
    font: inherit;
  }
  form {
    display: flex;
    gap: 8px;
  }
  form input {
    flex: 1;
    min-width: 0;
    padding: 6px 10px;
  }
  .question {
    width: fit-content;
    max-width: 80%;
    margin: 12px 0 8px auto;
    padding: 6px 12px;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 12px;
    white-space: pre-wrap;
  }
  .reply {
    margin: 0 0 8px;
    white-space: pre-wrap;
  }
  form {
    margin-top: 12px;
  }
  .small {
    margin-top: 4px;
    font-size: 12px;
  }
  .more {
    margin-top: 10px;
  }
</style>
