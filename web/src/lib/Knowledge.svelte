<script lang="ts">
  import { onMount } from 'svelte'
  import { api, ago, run, s, shortPath, type Settings } from './store.svelte'
  import TopBar from './TopBar.svelte'

  type Index = { root: string; files: number; chunks: number; terms: number; built_at: string; truncated: boolean }
  type Hit = { path: string; start: number; end: number; score: number; text: string }

  let folders = $state<string[]>([...(s.settings?.knowledge ?? [])])
  let adding = $state('')
  let indexes = $state<Index[] | null>(null)
  let query = $state('')
  let scope = $state('knowledge')
  let hits = $state<Hit[] | null>(null)
  let searching = $state(false)
  const workspaces = $derived(s.workspaces.filter((w) => !w.oneshot && !w.job))

  async function refresh() {
    indexes = null
    const r = await run(api('POST', '/api/rag/status'))
    indexes = r?.indexes ?? []
  }
  onMount(refresh)

  async function save(list: string[]) {
    const r = await run(api<Settings>('PUT', '/api/settings', { ...s.settings, knowledge: list }))
    if (r) {
      s.settings = r
      folders = [...r.knowledge]
      refresh()
    }
  }

  async function search(e: Event) {
    e.preventDefault()
    if (!query.trim()) return
    searching = true
    const ws = scope === 'knowledge' ? null : scope
    const r = await run(api('POST', '/api/rag/search', { query, k: 10, workspace: ws, scope: ws ? 'all' : 'knowledge' }))
    hits = r?.hits ?? []
    searching = false
  }
</script>

<TopBar title="Knowledge" sub="What agents can find with the search tool" />
<div class="page">
  <div class="page-body">
    {#if !s.settings?.rag}
      <p class="card warn">The search tool is off. Turn it on in Settings → Speed and tokens.</p>
    {/if}
    <section class="card">
      <h3>Knowledge folders</h3>
      <p class="muted small">Every agent can search these (docs, notes, other projects), as well as its own workspace folder. Files ignored by git, build output and binaries are skipped.</p>
      {#each folders as f, i}
        <div class="row line">
          <code class="grow">{shortPath(f)}</code>
          <button class="small ghost danger" onclick={() => save(folders.filter((_, j) => j !== i))}>Remove</button>
        </div>
      {/each}
      <form class="row" onsubmit={(e) => { e.preventDefault(); if (adding.trim()) { save([...folders, adding.trim()]); adding = '' } }}>
        <input class="grow" bind:value={adding} placeholder="~/projects/docs" />
        <button class="small" disabled={!adding.trim()}>Add folder</button>
      </form>
    </section>

    <section class="card">
      <div class="row"><h3 class="grow">Indexes</h3><button class="small ghost" onclick={refresh}>Refresh</button></div>
      {#if indexes === null}
        <p class="muted">Indexing…</p>
      {:else if indexes.length === 0}
        <p class="muted small">Nothing indexed yet. Folders are indexed the first time something searches them.</p>
      {:else}
        {#each indexes as ix}
          <div class="ix">
            <code>{shortPath(ix.root)}</code>
            <span class="muted small">{ix.files} files · {ix.chunks} chunks · {ago(ix.built_at)}{ix.truncated ? ' · too big, partly indexed' : ''}</span>
          </div>
        {/each}
      {/if}
    </section>

    <section class="card">
      <h3>Try a search</h3>
      <form class="row" onsubmit={search}>
        <input class="grow" bind:value={query} placeholder="invoice tax rounding" />
        <select bind:value={scope}>
          <option value="knowledge">Knowledge folders</option>
          {#each workspaces as w}<option value={w.id}>{w.name} + knowledge</option>{/each}
        </select>
        <button class="small primary" disabled={searching || !query.trim()}>Search</button>
      </form>
      {#if hits}
        {#each hits as h}
          <details class="hit">
            <summary><code>{shortPath(h.path)}:{h.start}-{h.end}</code> <span class="muted small">score {h.score.toFixed(1)}</span></summary>
            <pre>{h.text}</pre>
          </details>
        {:else}
          <p class="muted">No matches.</p>
        {/each}
      {/if}
    </section>
  </div>
</div>

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .small {
    font-size: 12.5px;
  }
  .line {
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  code {
    overflow-wrap: anywhere;
  }
  .ix {
    display: flex;
    flex-direction: column;
    gap: 2px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .warn {
    color: var(--orange);
    margin: 0;
  }
  .hit {
    border: 1px solid var(--border);
    border-radius: 8px;
  }
  .hit summary {
    padding: 6px 10px;
    cursor: pointer;
  }
  .hit pre {
    margin: 0;
    padding: 8px 10px;
    border-top: 1px solid var(--border);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 320px;
    overflow: auto;
  }
</style>
