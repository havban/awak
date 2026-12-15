<script lang="ts">
  import { onMount } from 'svelte'
  import { api, connect, crewById, go, loadState, openWs, pathView, s, viewExists, wsById, type View } from './lib/store.svelte'
  import Sidebar from './lib/Sidebar.svelte'
  import Chat from './lib/Chat.svelte'
  import Terminal from './lib/Terminal.svelte'
  import NewWorkspace from './lib/NewWorkspace.svelte'
  import Schedules from './lib/Schedules.svelte'
  import Settings from './lib/Settings.svelte'
  import QuickPrompt from './lib/QuickPrompt.svelte'
  import Hire from './lib/Hire.svelte'
  import CrewPage from './lib/CrewPage.svelte'
  import Board from './lib/Board.svelte'
  import TopBar from './lib/TopBar.svelte'
  import Knowledge from './lib/Knowledge.svelte'
  import Skills from './lib/Skills.svelte'
  import Playbooks from './lib/Playbooks.svelte'
  import RepeatCards from './lib/RepeatCards.svelte'
  import PluginPage from './lib/PluginPage.svelte'
  import Usage from './lib/Usage.svelte'
  import Replies from './lib/Replies.svelte'
  import Toasts from './lib/Toasts.svelte'

  let tokenInput = $state('')
  let loginError = $state('')
  let busy = $state(false)

  async function start() {
    try {
      // What to open: the URL (a reload, a shared link), a notification
      // (/?ws=<id>), or where the app was left last time.
      const fromUrl = pathView(location.pathname)
      const fromNotification = new URLSearchParams(location.search).get('ws')
      const last: View = s.view
      await loadState()
      connect()
      // Home is always the first entry, so Back from anything returns to it
      // instead of closing the tab or leaving the app.
      go({ k: 'home' }, 'replace')
      const target = fromUrl && fromUrl.k !== 'home' ? fromUrl : last
      if (fromNotification && wsById(fromNotification)) openWs(fromNotification)
      else if (target.k !== 'home' && viewExists(target)) go(target)
      // Narrow screens start on the list unless something is open.
      s.nav = s.view.k === 'home'
    } catch {
      s.authed = false
    } finally {
      s.checked = true
    }
  }

  async function login(e: Event) {
    e.preventDefault()
    busy = true
    loginError = ''
    try {
      await api('POST', '/api/login', { token: tokenInput.trim() })
      await start()
    } catch (err: any) {
      loginError = err.status === 401 ? 'That token was not accepted.' : err.message
    } finally {
      busy = false
    }
  }

  onMount(() => {
    start()
    // The service worker forwards notification taps here.
    navigator.serviceWorker?.addEventListener('message', (e) => {
      if (e.data?.open) openWs(e.data.open)
    })
  })

  const v = $derived(s.view)
  const ws = $derived(v.k === 'ws' ? wsById(v.id) : null)
  const attention = $derived(s.workspaces.filter((w) => w.unread > 0 || w.status === 'waiting').length)
  $effect(() => {
    document.title = attention ? `(${attention}) awak` : 'awak'
    ;(navigator as any).setAppBadge?.(attention).catch?.(() => {})
  })

  /** The sidebar's order: crew members (their chats), then workspaces. */
  function order(): View[] {
    const crews = s.crews.filter((c) => !c.archived_at).map((c) => ({ k: 'crew', id: c.id, tab: 'chat' }) as View)
    const ws = s.workspaces.filter((w) => !w.oneshot && !w.crew).map((w) => ({ k: 'ws', id: w.id }) as View)
    return [...crews, ...ws]
  }

  function onKey(e: KeyboardEvent) {
    // Hardware keyboards (iPad, desktop browsers), as in the desktop app.
    if (e.key === 'Escape' && s.nav && !s.view.k.startsWith('home')) {
      s.nav = false
      return
    }
    if ((e.metaKey || e.ctrlKey) && e.key === ',') {
      e.preventDefault()
      go({ k: 'settings' })
      return
    }
    if (!e.altKey) return
    if (e.code === 'ArrowDown' || e.code === 'ArrowUp') {
      const list = order()
      if (!list.length) return
      e.preventDefault()
      const cur = list.findIndex((v) => v.k === s.view.k && 'id' in v && 'id' in s.view && v.id === (s.view as any).id)
      const n = list.length
      const next = e.code === 'ArrowDown' ? (cur + 1 + n) % n : cur < 0 ? n - 1 : (cur - 1 + n) % n
      go(list[next])
      return
    }
    if (e.code === 'KeyN') {
      // New work is a crew job, on the team board.
      e.preventDefault()
      go(s.crews.some((c) => !c.archived_at) ? { k: 'board' } : { k: 'hire' })
    } else if (e.code === 'KeyU') {
      e.preventDefault()
      const w = s.workspaces.find((w) => w.status === 'waiting') ?? s.workspaces.find((w) => w.unread > 0)
      if (w) openWs(w.id)
    }
  }
</script>

<svelte:window onkeydown={onKey} />

{#if !s.checked}
  <div class="splash"><img src="/icon.svg" alt="" width="64" /></div>
{:else if !s.authed}
  <form class="login" onsubmit={login}>
    <h1><img src="/icon.svg" alt="" /> awak</h1>
    <p class="muted">Paste the access token. On the machine that runs awak, <code>awak token</code> prints it.</p>
    <input type="password" bind:value={tokenInput} placeholder="token" autocomplete="current-password" autocapitalize="off" />
    <button class="primary" disabled={busy || !tokenInput.trim()}>Sign in</button>
    {#if loginError}<p class="err">{loginError}</p>{/if}
  </form>
{:else}
  <div class="shell" class:nav={s.nav}>
    <Sidebar />
    <button class="scrim" aria-label="Close the list" onclick={() => (s.nav = false)}></button>
    <main class:toasting={s.toasts.length > 0 && v.k !== 'ws'}>
      {#if v.k === 'new'}
        <NewWorkspace />
      {:else if v.k === 'quick'}
        <QuickPrompt />
      {:else if v.k === 'schedules'}
        <Schedules />
      {:else if v.k === 'settings'}
        <Settings />
      {:else if v.k === 'knowledge'}
        <Knowledge />
      {:else if v.k === 'skills'}
        <Skills />
      {:else if v.k === 'playbooks'}
        <Playbooks />
      {:else if v.k === 'plugin'}
        <PluginPage plugin={v.plugin} page={v.page} />
      {:else if v.k === 'usage'}
        <Usage />
      {:else if v.k === 'replies'}
        <Replies />
      {:else if v.k === 'hire'}
        <Hire />
      {:else if v.k === 'board'}
        <TopBar title="Team board" sub="Every crew member's jobs" />
        <div class="page"><div class="page-body wide"><RepeatCards /><Board /></div></div>
      {:else if v.k === 'crew' && crewById(v.id)}
        {#key v.id}<CrewPage crew={crewById(v.id)!} tab={v.tab} />{/key}
      {:else if ws}
        {#key ws.id}
          {#if ws.kind === 'chat' || (ws.chat_view && !s.showTerminal[ws.id])}<Chat {ws} />{:else}<Terminal {ws} />{/if}
        {/key}
      {:else}
        <TopBar title="awak" sub={s.host ? `agents run on ${s.host}` : ''} />
        <div class="empty">
          <img src="/icon.svg" alt="" width="56" />
          <p>Pick a crew member and give them a job, or hire someone.</p>
          <div class="row center">
            <button class="primary" onclick={() => go({ k: 'hire' })}>Hire crew</button>
          </div>
        </div>
      {/if}
    </main>
  </div>
{/if}

<Toasts />

<style>
  .shell {
    display: grid;
    grid-template-columns: 320px 1fr;
    height: 100%;
    position: relative;
  }
  main {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .scrim {
    display: none;
  }
  /* Toasts over a page (not a chat): the page leaves them room on the
     right, so they cover none of its buttons (Toasts.svelte: 340px wide). */
  @media (min-width: 1000px) {
    main.toasting :global(.page) {
      padding-right: 350px;
    }
  }
  .splash {
    height: 100%;
    display: grid;
    place-items: center;
    opacity: 0.6;
  }
  .empty {
    margin: auto;
    text-align: center;
    color: var(--muted);
    padding: 24px;
  }
  .center {
    justify-content: center;
  }
  .login {
    max-width: 380px;
    margin: 16vh auto 0;
    padding: 24px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .login h1 {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 0;
  }
  .login h1 img {
    width: 36px;
  }
  /* iPad portrait, Slide Over and phones: the list slides over the page. */
  @media (max-width: 900px) {
    .shell {
      grid-template-columns: 1fr;
    }
    .shell :global(aside) {
      position: absolute;
      inset: 0 auto 0 0;
      width: min(340px, 88vw);
      z-index: 30;
      transform: translateX(-102%);
      transition: transform 0.2s ease;
      box-shadow: 8px 0 30px #0009;
    }
    .shell.nav :global(aside) {
      transform: none;
    }
    .shell.nav .scrim {
      display: block;
      position: absolute;
      inset: 0;
      z-index: 20;
      background: #0007;
      border: none;
      border-radius: 0;
    }
  }
  @media (max-width: 560px) {
    .shell :global(aside) {
      width: 100vw;
    }
  }
</style>
