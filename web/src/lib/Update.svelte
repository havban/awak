<script lang="ts">
  import { onMount } from 'svelte'
  import { api, run, s, toast } from './store.svelte'

  // The server's version and its update: check, install (with its progress)
  // and restart, like the desktop app's panel under the sidebar.
  type Status = {
    current: string
    busy: number
    state: { latest: string | null; installing: string | null; ready: string | null; error: string | null }
    progress: { version: string; stage: string; done: number; total: number | null } | null
    /** Just updated: the version and its release notes, until dismissed. */
    whats_new: { version: string; notes: string } | null
  }
  let notesOpen = $state(false)
  async function dismiss() {
    await api('DELETE', '/api/update/whats-new').catch(() => {})
    if (st) st.whats_new = null
  }
  let st = $state<Status | null>(null)
  let checking = $state(false)
  let restarting = $state(false)
  const newer = (a: string, b: string) => {
    const v = (x: string) => x.replace(/^v/, '').split('.').map((p) => parseInt(p) || 0)
    const [x, y] = [v(a), v(b)]
    for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0)
    return false
  }
  const offered = $derived(st?.state.latest && newer(st.state.latest, st.current) && st.state.latest !== st.state.ready ? st.state.latest : null)

  async function load(check = false) {
    if (check) checking = true
    st = (await api<Status>('POST', '/api/update', { check }).catch(() => null)) ?? st
    checking = false
  }
  onMount(() => {
    // What runs now at once; the newest release when the check answers.
    load().then(() => load(true))
    // The notes after an update arrive a moment after awak starts.
    const soon = setTimeout(() => load(), 10_000)
    const hourly = setInterval(() => load(true), 3_600_000)
    return () => {
      clearInterval(hourly)
      clearTimeout(soon)
    }
  })
  // Installing: its progress every second.
  $effect(() => {
    if (!st?.state.installing) return
    const t = setInterval(() => load(), 1000)
    return () => clearInterval(t)
  })

  async function install() {
    const r = await run(api<Status>('POST', '/api/update/install', {}))
    if (r) st = r
  }
  async function restart() {
    if (st?.busy && !confirm(`${st.busy} chat${st.busy === 1 ? ' is' : 's are'} working. Restarting cuts their replies short; they carry on after it. Restart now?`)) return
    restarting = true
    await run(api('POST', '/api/update/restart', {}))
    // Back on the new version: the page loads again with its web app.
    const was = st?.current
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 2000))
      const now = await api<Status>('POST', '/api/update', {}).catch(() => null)
      if (now && now.current !== was) return location.reload()
      if (now && i > 5) return location.reload()
    }
    restarting = false
    toast({ ws: null, title: 'awak did not come back', body: 'Check the server.' })
  }
  const mb = (b: number) => (b / 1_048_576).toFixed(1)
</script>

{#if st}
  <div class="upd">
    {#if restarting}
      <span class="muted small">Restarting…</span>
    {:else if st.state.installing}
      {@const p = st.progress}
      <div class="small">Updating to v{p?.version || st.state.installing}</div>
      {#if p?.total}<div class="bar"><i style="width: {Math.min(100, (p.done * 100) / p.total)}%"></i></div>{/if}
      <div class="muted small">{p?.stage || 'Starting'}…{#if p?.total} {mb(p.done)} of {mb(p.total)} MB · {Math.floor((p.done * 100) / p.total)}%{:else if p?.done} {mb(p.done)} MB{/if}</div>
    {:else if st.state.ready}
      <div class="small ok">v{st.state.ready} is installed.</div>
      <div class="row"><button class="small primary" onclick={restart}>Restart now</button><span class="muted small">{st.busy ? `${st.busy} chat${st.busy === 1 ? '' : 's'} working` : 'Chats carry on after it.'}</span></div>
    {:else if st.whats_new}
      <div class="row"><span class="small ok grow">Updated to v{st.whats_new.version}</span><button class="small ghost" onclick={() => (notesOpen = !notesOpen)}>{notesOpen ? 'Hide' : "What's new"}</button><button class="small ghost" onclick={dismiss} aria-label="Dismiss">✕</button></div>
      {#if notesOpen}<div class="notes small muted">{st.whats_new.notes || 'The release notes could not be fetched.'}</div>{/if}
    {:else if offered}
      <button class="small primary wide" onclick={install}>Update to v{offered}</button>
    {:else}
      <div class="row"><span class="muted small grow">awak v{st.current}{s.host ? ` on ${s.host}` : ''}</span><button class="small ghost" disabled={checking} onclick={() => load(true)}>{checking ? 'Checking…' : 'Check for updates'}</button></div>
    {/if}
    {#if st.state.error && !st.state.installing}<div class="small err">Update failed: {st.state.error}</div>{/if}
  </div>
{/if}

<style>
  .upd {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 4px 0 6px;
  }
  .notes {
    white-space: pre-wrap;
    max-height: 220px;
    overflow-y: auto;
  }
  .wide {
    width: 100%;
  }
  .bar {
    height: 4px;
    border-radius: 2px;
    background: var(--panel2);
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .ok {
    color: var(--green);
  }
  .err {
    color: var(--red);
  }
</style>
