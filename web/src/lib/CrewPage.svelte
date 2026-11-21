<script lang="ts">
  import { api, crewStatus, deskOf, go, jobsOf, pronouns, run, s, shortPath, statusLabel, type Crew } from './store.svelte'
  import { md } from './format'
  import TopBar from './TopBar.svelte'
  import Chat from './Chat.svelte'
  import Board from './Board.svelte'
  import Avatar from './Avatar.svelte'

  let { crew, tab }: { crew: Crew; tab: 'chat' | 'board' | 'memory' | 'about' } = $props()

  const desk = $derived(deskOf(crew))
  const archived = $derived(!!crew.archived_at)
  const status = $derived(crewStatus(crew))
  const review = $derived(jobsOf(crew.id).filter((j) => j.column === 'review').length)

  let title = $state('')
  let details = $state('')
  let memory = $state<string | null>(null)
  let handTo = $state('')
  let letting = $state(false)

  function setTab(t: typeof tab) {
    go({ k: 'crew', id: crew.id, tab: t }, 'replace')
  }

  $effect(() => {
    if (tab === 'memory') api('POST', `/api/crew/${crew.id}/memory`).then((r) => (memory = r.text)).catch(() => (memory = ''))
  })

  async function addJob(e: Event) {
    e.preventDefault()
    if (!title.trim()) return
    const j = await run(api('POST', `/api/crew/${crew.id}/jobs`, { title, prompt: details }))
    if (j) {
      title = ''
      details = ''
    }
  }

  async function letGo() {
    const others = s.crews.filter((c) => !c.archived_at && c.id !== crew.id)
    const to = others.find((c) => c.id === handTo)
    const what = to ? `Their unfinished jobs go to ${to.name}.` : 'Their unfinished jobs are stopped.'
    if (!confirm(`Let ${crew.name} go? ${what} Their past jobs, chats and memory are kept, read-only.`)) return
    if ((await run(api('POST', `/api/crew/${crew.id}/let-go`, { to: handTo || null }))) !== undefined) letting = false
  }

  async function interrupt() {
    if (desk) await run(api('POST', `/api/workspaces/${desk.id}/do/interrupt`))
  }
  async function newChat() {
    if (desk && confirm(`Start a new conversation with ${crew.name}? Their memory file stays.`))
      await run(api('POST', `/api/workspaces/${desk.id}/do/clear`))
  }
</script>

<TopBar
  title={crew.name}
  sub={`${pronouns(crew)} · ${crew.preset} · ${shortPath(crew.cwd)}${archived ? ' · let go' : desk ? ' · ' + statusLabel({ ...desk, status }) : ''}`}
>
  {#if desk && (desk.status === 'working' || desk.status === 'waiting')}
    <button class="danger small" onclick={interrupt}>Stop</button>
  {/if}
</TopBar>
<nav class="tabs">
  <span class="me"><Avatar {crew} size={34} /></span>
  <button class:on={tab === 'chat'} onclick={() => setTab('chat')}>Chat</button>
  <button class:on={tab === 'board'} onclick={() => setTab('board')}>Board {#if review}<span class="badge">{review}</span>{/if}</button>
  <button class:on={tab === 'memory'} onclick={() => setTab('memory')}>Memory</button>
  <button class:on={tab === 'about'} onclick={() => setTab('about')}>About</button>
</nav>

{#if tab === 'chat'}
  {#if desk}
    {#key desk.id}<Chat ws={desk} header={false} readonly={archived} />{/key}
  {:else}
    <p class="muted pad">Their chat is gone.</p>
  {/if}
{:else if tab === 'board'}
  <div class="page">
    <div class="page-body wide">
      {#if !archived}
        <form class="card add" onsubmit={addJob}>
          <input bind:value={title} placeholder={`New job for ${crew.name}`} />
          {#if title.trim()}<textarea bind:value={details} rows="3" placeholder="Instructions (optional; the title is used if empty)"></textarea>{/if}
          <div><button class="primary small" disabled={!title.trim()}>Add to backlog</button></div>
        </form>
      {/if}
      <Board crew={crew.id} />
    </div>
  </div>
{:else if tab === 'memory'}
  <div class="page">
    <div class="page-body">
      <p class="muted">{crew.name} keeps this file up to date; other crew members can read it.</p>
      {#if memory === null}<p class="muted">Loading…</p>{:else}<div class="card md">{@html md(memory || '_Empty._')}</div>{/if}
    </div>
  </div>
{:else}
  <div class="page">
    <div class="page-body">
      <div class="card portrait">
        <Avatar {crew} size={128} />
        <div>
          <h3>{crew.name}</h3>
          <p class="muted small">{pronouns(crew)} · {crew.preset}</p>
          {#if !archived}<button class="small" onclick={() => run(api('POST', `/api/crew/${crew.id}/look`))}>New look</button>{/if}
        </div>
      </div>
      <div class="card">
        <h3>Role</h3>
        <p>{crew.brief || 'No role description.'}</p>
        <div class="row muted small">
          <span>Hired {new Date(crew.created_at).toLocaleDateString()}</span>
          {#if crew.model}<span>· {crew.model}</span>{/if}
          <span>· {s.modes.find((m) => m.id === crew.permission_mode)?.label ?? crew.permission_mode}</span>
        </div>
      </div>
      <div class="card">
        <h3>Personality</h3>
        <p class="muted small">How {crew.name} talks to you. It never changes how well they work.</p>
        {#each s.traits as t, i}
          {@const v = Object.values(crew.traits)[i] as number}
          <div class="trait">
            <span>{t.name}</span>
            <div class="bar"><i style="width: {v * 10}%"></i></div>
            <span class="muted small">{v <= 3 ? t.low : v >= 7 ? t.high : 'in between'}</span>
          </div>
        {/each}
      </div>
      {#if !archived && desk}
        <div class="row">
          <button onclick={newChat}>New conversation</button>
          <button class="danger" onclick={() => (letting = !letting)}>Let {crew.name} go…</button>
        </div>
        {#if letting}
          <div class="card">
            <label class="field">Unfinished jobs
              <select bind:value={handTo}>
                <option value="">Stop them</option>
                {#each s.crews.filter((c) => !c.archived_at && c.id !== crew.id) as c}<option value={c.id}>Hand over to {c.name}</option>{/each}
              </select>
            </label>
            <div class="row" style="margin-top: 10px"><button class="danger" onclick={letGo}>Let go</button></div>
          </div>
        {/if}
      {:else if archived}
        <p class="muted">Let go on {new Date(crew.archived_at!).toLocaleDateString()}. Their jobs, chats and memory are kept read-only.</p>
      {/if}
    </div>
  </div>
{/if}

<style>
  .tabs {
    display: flex;
    gap: 4px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
    flex: none;
    overflow-x: auto;
  }
  .tabs button {
    background: transparent;
    border-color: transparent;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .tabs .on {
    background: var(--panel2);
    border-color: var(--border);
    color: var(--accent);
  }
  .badge {
    background: var(--purple);
    color: #111;
    font-size: 11px;
    font-weight: 700;
    border-radius: 9px;
    padding: 0 6px;
  }
  .me {
    display: flex;
    align-items: center;
    margin-right: 4px;
  }
  .portrait {
    display: flex;
    gap: 16px;
    align-items: center;
  }
  .portrait p {
    margin: 4px 0 10px;
  }
  .pad {
    padding: 16px;
  }
  .add {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .small {
    font-size: 12.5px;
  }
  .trait {
    display: grid;
    grid-template-columns: 90px 1fr 150px;
    gap: 10px;
    align-items: center;
    margin: 6px 0;
    font-size: 13.5px;
  }
  .bar {
    height: 6px;
    background: var(--panel2);
    border-radius: 3px;
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--accent);
  }
</style>
