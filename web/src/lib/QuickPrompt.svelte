<script lang="ts">
  import { api, go, run, s } from './store.svelte'
  import { startsWith } from './models'
  import TopBar from './TopBar.svelte'
  import AccountSelect from './AccountSelect.svelte'

  let cwd = $state(s.settings?.quick_folder || '~')
  // Empty: its account's (the box says which).
  let model = $state('')
  let mode = $state(s.settings?.quick_permission_mode ?? 'default')
  let text = $state('')
  let account = $state('')
  let busy = $state(false)

  async function ask(e: Event) {
    e.preventDefault()
    if (!text.trim()) return
    busy = true
    const w = await run(api('POST', '/api/ask', { cwd, model: model || null, permission_mode: mode, prompt: text, account: account || null }), "Couldn't ask")
    busy = false
    if (w) go({ k: 'ws', id: w.id }, 'replace')
  }
</script>

<TopBar title="Quick prompt" sub="Claude answers once in this folder and exits" />
<div class="page">
  <form class="page-body" onsubmit={ask}>
    <label class="field">Ask
      <textarea bind:value={text} rows="5" placeholder="Why does the build fail?"></textarea>
    </label>
    <div class="fields">
      <label class="field">Folder <input bind:value={cwd} /></label>
      <label class="field">Model <input bind:value={model} placeholder={startsWith(account, true)} list="qmodels" /></label>
      <label class="field">Permissions
        <select bind:value={mode}>{#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}</select>
      </label>
    </div>
    <AccountSelect bind:value={account} inherit />
    <datalist id="qmodels"><option value="opus"></option><option value="claude-opus-5-6"></option><option value="sonnet"></option><option value="haiku"></option></datalist>
    <p class="muted">The answer opens here as a chat once it starts. Reply in it to go on, or use its ⋯ menu to keep it as a chat.</p>
    <div><button class="primary" disabled={busy || !text.trim()}>Ask</button></div>
  </form>
</div>
