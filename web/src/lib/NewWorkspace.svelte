<script lang="ts">
  import { onMount } from 'svelte'
  import { api, go, s, shortPath } from './store.svelte'
  import { startsWith } from './models'
  import TopBar from './TopBar.svelte'
  import AccountSelect from './AccountSelect.svelte'

  let name = $state('')
  let cwd = $state('')
  let kind = $state<'chat' | 'terminal'>(s.settings?.kind ?? 'chat')
  // Empty: its account's (the box says which).
  let model = $state('')
  let mode = $state(s.settings?.permission_mode ?? 'default')
  let promptText = $state('')
  let account = $state('')
  let busy = $state(false)
  let error = $state('')
  let browse: { path: string; parent: string | null; git: boolean; dirs: string[] } | null = $state(null)

  async function browseTo(path: string) {
    try {
      browse = await api('POST', `/api/dirs?path=${encodeURIComponent(path)}`)
      cwd = browse!.path
    } catch (e: any) {
      error = e.message
    }
  }

  onMount(() => browseTo(s.settings?.folder || localStorage.getItem('awak-last-cwd') || '~'))

  async function create(e: Event) {
    e.preventDefault()
    busy = true
    error = ''
    try {
      const w = await api('POST', '/api/workspaces', {
        name: name || null,
        cwd,
        kind,
        model: model || null,
        permission_mode: mode,
        prompt: promptText || null,
        account: account || null,
      })
      localStorage.setItem('awak-last-cwd', browse?.parent ?? cwd)
      go({ k: 'ws', id: w.id }, 'replace')
    } catch (e: any) {
      error = e.message
    } finally {
      busy = false
    }
  }
</script>

<TopBar title="New chat" />
<div class="page">
<form class="page-body" onsubmit={create}>

  <label>Folder
    <input bind:value={cwd} onchange={() => browseTo(cwd)} onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); browseTo(cwd) } }} />
  </label>
  {#if browse}
    <div class="browser">
      {#if browse.parent}<button type="button" onclick={() => browseTo(browse!.parent!)}>‹ ..</button>{/if}
      {#each browse.dirs as d}
        <button type="button" onclick={() => browseTo(browse!.path + '/' + d)}>{d}</button>
      {/each}
    </div>
    <p class="hint">{shortPath(browse.path) === '~' ? 'Home: ~' : `Folder: ${shortPath(browse.path)}`}{browse.git ? ' · git repository' : ''}</p>
  {/if}

  <div class="grid">
    <label>Name <input bind:value={name} placeholder="folder name" /></label>
    <label>Model <input bind:value={model} placeholder={startsWith(account)} list="models" /></label>
    <datalist id="models"><option value="opus"></option><option value="claude-opus-5-6"></option><option value="sonnet"></option><option value="haiku"></option></datalist>
  </div>

  <fieldset>
    <legend>Interface</legend>
    <label class="radio"><input type="radio" bind:group={kind} value="chat" /> <b>Chat</b> — rendered messages, permission buttons, works well on a phone</label>
    {#if s.terminal}<label class="radio"><input type="radio" bind:group={kind} value="terminal" /> <b>Terminal</b> — the agent's own interface, keeps running when you close the page</label>{/if}
  </fieldset>

  <label>Permissions
    <select bind:value={mode}>
      {#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}
    </select>
  </label>

  <AccountSelect bind:value={account} inherit />

  <label>First prompt (optional)
    <textarea bind:value={promptText} rows="4"></textarea>
  </label>

  {#if error}<p class="err">{error}</p>{/if}
  <button class="primary" disabled={busy || !cwd}>Create</button>
</form>
</div>

<style>
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    color: var(--muted);
  }
  label input,
  label select,
  label textarea {
    color: var(--fg);
    font-size: 14px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 200px), 1fr));
    gap: 12px;
  }
  .browser {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    max-height: 180px;
    overflow-y: auto;
  }
  .browser button {
    font-size: var(--fs-sm);
    padding: 4px 8px;
  }
  .hint {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  fieldset {
    border: 1px solid var(--border);
    border-radius: 8px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  legend {
    font-size: 13px;
    color: var(--muted);
  }
  .radio {
    flex-direction: row;
    align-items: baseline;
    gap: 8px;
    color: var(--fg);
  }
  .err {
    color: var(--red);
  }
</style>
