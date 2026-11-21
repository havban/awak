<script lang="ts">
  import { onMount } from 'svelte'
  import { api, run, s, toast, type Settings } from './store.svelte'
  import TopBar from './TopBar.svelte'
  import * as push from './push'

  let f: Settings = $state({ ...s.settings! })
  let saved = $state(false)
  let pushOn = $state(false)
  let pushBusy = $state(false)
  const why = push.blocker()

  onMount(async () => {
    pushOn = !!(await push.current().catch(() => null))
  })

  async function save(e: Event) {
    e.preventDefault()
    const r = await run(api<Settings>('PUT', '/api/settings', { ...f, crew_max_subagents: Number(f.crew_max_subagents), crew_reminder_minutes: Number(f.crew_reminder_minutes) }))
    if (r) {
      s.settings = r
      f = { ...r }
      saved = true
      setTimeout(() => (saved = false), 2000)
    }
  }

  async function togglePush() {
    pushBusy = true
    try {
      if (pushOn) await push.disable()
      else await push.enable()
      pushOn = !pushOn
    } catch (e: any) {
      toast({ ws: null, title: 'Notifications', body: e.message })
    } finally {
      pushBusy = false
    }
  }

  async function signOut() {
    await push.disable().catch(() => {})
    await api('POST', '/api/logout').catch(() => {})
    location.reload()
  }
</script>

<TopBar title="Settings" sub={`awak ${s.version} on ${s.host}`} />
<div class="page">
  <form class="page-body" onsubmit={save}>
    <section class="card">
      <h3>This device</h3>
      <div class="row between">
        <div>
          <b>Notifications</b>
          <div class="muted small">When an agent finishes, needs permission or asks you something, even while awak is closed.</div>
        </div>
        {#if !why}
          <button type="button" class={pushOn ? '' : 'primary'} disabled={pushBusy} onclick={togglePush}>{pushOn ? 'Turn off' : 'Turn on'}</button>
        {/if}
      </div>
      {#if why}<p class="note">{why}</p>{/if}
      {#if pushOn}<button type="button" class="small" onclick={() => run(api('POST', '/api/push/test'))}>Send a test notification</button>{/if}
      <div class="row between top-gap">
        <span class="muted small">Signed in on this device.</span>
        <button type="button" class="danger small" onclick={signOut}>Sign out</button>
      </div>
    </section>

    <section class="card">
      <h3>New workspaces</h3>
      <div class="fields">
        <label class="field">Folder <input bind:value={f.folder} placeholder="the last one used" /></label>
        <label class="field">Model <input bind:value={f.model} placeholder="Claude Code's default" list="models" /></label>
        <label class="field">Permissions
          <select bind:value={f.permission_mode}>{#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}</select>
        </label>
        <label class="field">Interface
          <select bind:value={f.kind}><option value="chat">Chat</option>{#if s.terminal}<option value="terminal">Terminal</option>{/if}</select>
        </label>
      </div>
    </section>

    <section class="card">
      <h3>Quick prompts</h3>
      <div class="fields">
        <label class="field">Folder <input bind:value={f.quick_folder} placeholder="home folder" /></label>
        <label class="field">Model <input bind:value={f.quick_model} placeholder="Claude Code's default" list="models" /></label>
        <label class="field">Permissions
          <select bind:value={f.quick_permission_mode}>{#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}</select>
        </label>
      </div>
    </section>

    <section class="card">
      <h3>Crew</h3>
      <div class="fields">
        <label class="field">Jobs each crew member runs at once <input type="number" min="1" max="10" bind:value={f.crew_max_subagents} /></label>
        <label class="field">Remind me about jobs waiting for review every (minutes, 0 for never) <input type="number" min="0" bind:value={f.crew_reminder_minutes} /></label>
      </div>
    </section>
    <datalist id="models"><option value="opus"></option><option value="sonnet"></option><option value="haiku"></option></datalist>

    <div class="row">
      <button class="primary">Save</button>
      {#if saved}<span class="muted">Saved.</span>{/if}
    </div>
  </form>
</div>

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .between {
    justify-content: space-between;
    flex-wrap: nowrap;
  }
  .small {
    font-size: 12.5px;
  }
  .note {
    margin: 0;
    font-size: 13px;
    color: var(--orange);
  }
  .top-gap {
    border-top: 1px solid var(--border);
    padding-top: 10px;
  }
</style>
