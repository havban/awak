<script lang="ts">
  import { AGENTS, type Account, type Agent, pluginColor, pluginsInOrder, api, confirmAsk, toast, watchStatus, crewStatus, go, isConcierge, jobsOf, run, s, shortPath, windowTags, statusLabel, wsById, shortOfReset, whenAt, type Job, type Review, type View, sidebarOrder } from './store.svelte'
  import Avatar from './Avatar.svelte'
  import Update from './Update.svelte'

  // On a narrow screen the closed drawer is inert (App.svelte).
  let { hidden = false }: { hidden?: boolean } = $props()
  const active = (v: View) => JSON.stringify(v) === JSON.stringify(s.view)
  const isWs = (id: string) => s.view.k === 'ws' && s.view.id === id
  const isCrew = (id: string) => s.view.k === 'crew' && s.view.id === id

  const crews = $derived(s.crews.filter((c) => !c.archived_at))
  const gone = $derived(s.crews.filter((c) => c.archived_at))
  let showGone = $state(false)
  function summary(id: string): string {
    const js = jobsOf(id)
    const n = (c: string) => js.filter((j) => j.column === c).length
    return [n('doing') && `${n('doing')} doing`, n('backlog') && `${n('backlog')} in backlog`]
      .filter(Boolean)
      .join(' · ')
  }
  // No workspaces or quick prompts any more: work is crew jobs. Only awak's
  // own chats (the Concierge, the review log) show. A review's chat is
  // reached from its review.
  const ownChat = (w: { name: string; crew?: unknown; review?: boolean; archived?: boolean }) => !w.crew && !w.review && !w.archived && (w.name === 'inbox' || w.name === 'review-log')
  const plain = $derived(s.workspaces.filter(ownChat))

  // Open reviews on the list; finished ones (approved, commented, closed)
  // under History, newest first, their chats archived once done.
  const open = (r: Review) => r.state === 'reviewing' || r.state === 'waiting_fix' || r.state === 'waiting'
  const shownReviews = $derived(s.reviews.filter((r) => !r.dismissed).slice().sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at)))
  /** It waits on the user: ringed, and first. */
  const rings = (r: Review) => wsById(r.workspace)?.status === 'waiting' || needsOk(r) || runAsks(r)
  const isOpenReview = (r: Review) => !!r.workspace && isWs(r.workspace)
  const currentReviews = $derived(shownReviews.filter(open).sort((a, b) => Number(rings(b)) - Number(rings(a))))
  // Five of them, and never folded away: what waits on the user, and the open one.
  const fewReviews = $derived(currentReviews.filter((r, i) => i < 5 || rings(r) || isOpenReview(r)))
  const moreReviews = $derived(currentReviews.filter((r) => !fewReviews.includes(r)))
  let allReviews = $state(false)
  /** The reviews shown in full (by link). */
  const reviewOpen = $state<Record<string, boolean>>({})
  const oldReviews = $derived(shownReviews.filter((r) => !open(r)))
  let showOldReviews = $state(false)
  /** Auto replies waiting for the user's approval. */
  const toApprove = $derived(s.replies.filter((r) => r.state === 'pending' || r.state === 'failed').length)
  /** Slack and Teams signed in (background browser): from the last Test
   * or the inbox's last look. */
  let tested = $state<Record<string, { ok: boolean; why: string; at: number }>>({})
  // The awak for Teams extension, as the server sees it (checked each minute while Teams is read).
  let ext = $state<{ connected: boolean; connecting: boolean } | null>(null)
  $effect(() => {
    if (!s.settings?.background_browser) return
    const look = () => api<{ connected: boolean; connecting: boolean }>('POST', '/api/extension/status', {}).then((r) => (ext = r)).catch(() => {})
    look()
    const t = setInterval(look, 60_000)
    return () => clearInterval(t)
  })
  const teamsOut = $derived(!!s.settings?.background_browser && !!ext && !ext.connected && !ext.connecting)
  let testing = $state(false)
  function conn(name: string, watch: string): { cls: string; tip: string } {
    if (!s.settings?.background_browser) return { cls: 'c-off', tip: 'Teams reading is off. Turn on Settings → Slack and Teams → Read Teams with the Chrome extension.' }
    // Only a look since awak started counts: until then it is connecting.
    const w = s.watches.find((x) => x.name === watch)
    const fromWatch = w && w.fresh && w.last && !w.retrying ? { ok: !w.problem, why: w.problem ?? '', at: Date.parse(w.last) } : null
    const t = tested[name]
    const k = t && fromWatch ? (t.at >= fromWatch.at ? t : fromWatch) : t ?? fromWatch
    if (!k && w) return { cls: 'c-wait', tip: `${name}: connecting…` }
    if (!k) return { cls: 'c-off', tip: `${name}: not checked yet. Test checks it now.` }
    return k.ok ? { cls: 'c-ok', tip: `${name} is signed in.` } : { cls: 'c-bad', tip: `${name}: ${k.why}. Check the awak for Teams extension in Chrome (its pinned Teams tab is signed in, its token pasted).` }
  }
  async function testConnections() {
    testing = true
    const r = await run(api<any>('POST', '/api/browser/connections', {}), "Couldn't test the connections")
    testing = false
    if (Array.isArray(r)) for (const c of r) tested[c.name] = { ok: c.ok, why: c.why, at: Date.now() }
  }
  /** Auto review on or off (Settings: review requests). */
  async function toggleAuto() {
    if (!s.settings) return
    const on = !s.settings.review_inbox
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, review_inbox: on }), "Couldn't change auto review")
    if (r !== undefined) s.settings = { ...s.settings, review_inbox: on }
  }
  /** The chats under Reviews that are no single review's: the daily log. */
  const reviewChats = $derived(s.workspaces.filter((w) => w.review && !w.archived && !s.reviews.some((r) => r.workspace === w.id && !r.dismissed)))
  let reviewUrl = $state<string | null>(null)
  let reviewReply = $state('')
  /** On hold with nothing left for the author (every blocking comment
   * resolved, or not waiting for fixes): it waits for the user's OK. */
  const needsOk = (r: Review) => !!r.hold && !r.dismissed && (r.state === 'reviewing' || r.state === 'commented' || (r.state === 'waiting_fix' && !!r.blockers && r.blockers[0] === 0 && r.blockers[1] > 0))
  /** No review came from Jenkins: the user picks what now. */
  const runAsks = (r: Review) => r.run?.on === 'jenkins' && r.run.phase === 'failed'
  const runLabel = (run: NonNullable<Review['run']>) =>
    run.on === 'local' ? 'Local'
      : run.phase === 'running' && !run.link ? 'Jenkins · in the queue'
        : { queued: 'Jenkins · starting', sending: 'Jenkins · starting', running: 'Jenkins · running', done: 'Jenkins', failed: 'Jenkins · needs you', cancel: 'Jenkins · stopped', stopped: 'Jenkins · stopped' }[run.phase]
  const reviewLabel = (r: Review) => {
    const base = r.state === 'waiting_fix' && r.blockers && r.blockers[1] > 0 ? `monitoring · ${r.blockers[0]}/${r.blockers[1]} open`
      : r.state === 'waiting' ? `waiting for ${r.waiting_for || 'CI'}` : REVIEW_STATE[r.state][1]
    // Blocking comments still open: the author first, the user after.
    if (needsOk(r)) return 'needs your OK'
    if (runAsks(r)) return 'needs you'
    if (r.hold) return `${base} · then your OK`
    return base
  }
  const REVIEW_STATE: Record<Review['state'], [string, string]> = {
    reviewing: ['●', 'reviewing'],
    waiting_fix: ['◌', 'monitoring'],
    waiting: ['◌', 'waiting'],
    approved: ['✓', 'approved'],
    commented: ['✎', 'commented'],
    closed: ['×', 'closed'],
  }
  async function startReview(e: Event) {
    e.preventDefault()
    const url = (reviewUrl ?? '').trim()
    if (!/^https:\/\/github\.com\/[^/]+\/[^/]+\/pull\/\d+/.test(url)) return alert('Paste a GitHub pull request link')
    const w = await run(api('POST', '/api/reviews', { url, reply_to: reviewReply.trim() || null }), "Couldn't start the review")
    if (w) {
      reviewUrl = null
      reviewReply = ''
      go({ k: 'ws', id: w.id })
    }
  }
  function openReview(r: Review) {
    if (r.workspace && wsById(r.workspace)) go({ k: 'ws', id: r.workspace })
    else window.open(r.url, '_blank')
  }

  /** Accounts with usage read from their plan: the others show no empty rows. */
  const measured = $derived(s.accounts.filter((a) => s.usages[a.id]?.five_hour || s.usages[a.id]?.seven_day))
  /** The time, each minute: a usage window shows as empty once its reset passes. */
  let now = $state(Date.now())
  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 60_000)
    return () => clearInterval(t)
  })
  /** A window whose reset time has passed is empty again. */
  const passed = (v: [number, number] | null | undefined) => !!v && v[1] > 0 && v[1] * 1000 <= now
  function pct(v: [number, number] | null | undefined) {
    return v ? (passed(v) ? 0 : Math.round(v[0] * 100)) : null
  }
  function resets(v: [number, number] | null | undefined) {
    if (!v || !v[1] || passed(v)) return ''
    const d = new Date(v[1] * 1000)
    const today = d.toDateString() === new Date().toDateString()
    return `resets ${d.toLocaleString([], today ? { hour: '2-digit', minute: '2-digit' } : { weekday: 'short', hour: '2-digit', minute: '2-digit' })}`
  }
  const level = (p: number | null) => ((p ?? 0) >= 90 ? 'red' : (p ?? 0) >= 70 ? 'orange' : '')
  /** The plans under the sidebar by agent, in the accounts' order. */
  const planGroups = $derived.by(() => {
    const out: { agent: Agent; list: Account[] }[] = []
    for (const a of measured) {
      const agent = a.agent ?? 'claude'
      const g = out.find((x) => x.agent === agent)
      if (g) g.list.push(a)
      else out.push({ agent, list: [a] })
    }
    return out
  })
  /** An account with no plan left (used up, or at its cap): when it resets; '' if it has some. */
  function planOut(id: string): string {
    const u = s.usages[id]
    const st = s.settings
    const at = (w: [number, number] | null | undefined, cap: number | undefined) => !!w && (pct(w) ?? 0) >= (cap ?? 100)
    if (at(u?.seven_day, (st?.account_week_caps ?? st?.account_caps)?.[id])) return resets(u?.seven_day) || 'no plan left'
    if (at(u?.five_hour, st?.account_caps?.[id])) return resets(u?.five_hour) || 'no plan left'
    return ''
  }
  /** Runs out before it resets, at the current pace. */
  const planShort = (id: string) => !planOut(id) && !!s.forecasts?.accounts.find((f) => f.id === id)?.windows.some(shortOfReset)
  const openPlans = $state<Record<string, boolean>>({})
  let foldedPlans = $state<string[]>((() => { try { return JSON.parse(localStorage.getItem('awak.plansFolded') || '[]') } catch { return [] } })())
  function foldPlans(agent: string) {
    foldedPlans = foldedPlans.includes(agent) ? foldedPlans.filter((x) => x !== agent) : [...foldedPlans, agent]
    try { localStorage.setItem('awak.plansFolded', JSON.stringify(foldedPlans)) } catch { /* private mode */ }
  }
  /** Why a chat could not go on, unless it is at work again. */
  const problemOf = (w: { status: string; problem?: string | null } | undefined | null) =>
    w && w.status !== 'working' && w.status !== 'waiting' ? (w.problem ?? '') : ''
  /** A job's right-click menu in the sidebar: where it opens, and for which job. */
  let menu = $state<{ job: Job; crew: string; x: number; y: number } | null>(null)
  /** Where focus goes back to when the menu closes (it was opened from the keyboard). */
  let menuFrom: HTMLElement | null = null
  let menuEl = $state<HTMLDivElement | null>(null)
  function openMenu(e: MouseEvent, job: Job, crew: string) {
    e.preventDefault()
    e.stopPropagation()
    menuFrom = null
    menu = { job, crew, x: Math.min(e.clientX, window.innerWidth - 200), y: Math.min(e.clientY, window.innerHeight - 140 - 34 * s.crews.length) }
  }
  /** The menu from the keyboard: the ContextMenu key or Shift+F10. */
  function menuKey(e: KeyboardEvent, job: Job, crew: string) {
    if (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10')) return
    e.preventDefault()
    e.stopPropagation()
    const el = e.currentTarget as HTMLElement
    const r = el.getBoundingClientRect()
    menuFrom = el
    menu = { job, crew, x: Math.min(r.left + 16, window.innerWidth - 200), y: Math.min(r.bottom, window.innerHeight - 140 - 34 * s.crews.length) }
    setTimeout(() => menuEl?.querySelector<HTMLElement>('[role=menuitem]')?.focus())
  }
  function closeMenu() {
    menu = null
    menuFrom?.focus()
    menuFrom = null
  }
  function menuNav(e: KeyboardEvent) {
    const items = [...(menuEl?.querySelectorAll<HTMLElement>('[role=menuitem]') ?? [])]
    const i = items.indexOf(document.activeElement as HTMLElement)
    if (e.key === 'ArrowDown') items[(i + 1) % items.length]?.focus()
    else if (e.key === 'ArrowUp') items[(i - 1 + items.length) % items.length]?.focus()
    else if (e.key === 'Escape') closeMenu()
    else if (e.key === 'Tab') closeMenu()
    else return
    e.preventDefault()
  }
  function openJob(j: Job, crew: string) {
    if (j.column === 'backlog' || !j.worker) go({ k: 'crew', id: crew, tab: 'board' })
    else go({ k: 'ws', id: j.worker })
  }
  async function moveTo(name: string) {
    if (!menu) return
    const { job } = menu
    menu = null
    await run(api('POST', `/api/jobs/${job.id}/move`, { crew: name }), "Couldn't move the job")
  }
  async function menuAct(what: 'open' | 'pin' | 'rename') {
    if (!menu) return
    const { job, crew } = menu
    menu = null
    if (what === 'open') openJob(job, crew)
    else if (what === 'pin') await run(api('POST', `/api/jobs/${job.id}/pin`, { pinned: !job.pinned }), "Couldn't pin the job")
    else {
      const t = prompt('New job title', job.title)
      if (t?.trim()) await run(api('POST', `/api/jobs/${job.id}/rename`, { title: t }), "Couldn't rename")
    }
  }
</script>

<aside inert={hidden} aria-label="awak" tabindex="-1">
  <header>
    <span class="brand"><img src="/icon.svg" alt="" /> awak</span>
    <span class="conn" class:on={s.connected} title={s.connected ? `connected to ${s.host}` : 'reconnecting…'}><span class="sr-only">{s.connected ? 'Connected' : 'Reconnecting'}</span></span>
    <span class="host">{s.host}</span>
    <span class="grow"></span>
    {#if (s.settings?.nav_history ?? 3) > 0}
      <!-- Back and forward: the browser's own history of places. -->
      <span class="navbtns"><button class="ghost small navbtn" title="Back" aria-label="Back" onclick={() => history.back()}>‹</button><button class="ghost small navbtn" title="Forward" aria-label="Forward" onclick={() => history.forward()}>›</button></span>
    {/if}
    <button class="primary small" onclick={() => go({ k: 'hire' })}>+ Hire</button>
    <button class="ghost closenav" aria-label="Close the list" title="Close the list" onclick={() => (s.nav = false)}>✕</button>
  </header>

  {#snippet crewSection()}
    <div class="section"><h2 class="eyebrow">Crew</h2></div>
    {#each crews as c (c.id)}
      {@const st = crewStatus(c)}
      {@const jobs = jobsOf(c.id)}
      {@const doing = jobs.filter((j) => j.column === 'doing')}
      {@const desk = wsById(c.desk)}
      <div class="item crewitem" class:active={isCrew(c.id)} class:ring={st === 'waiting'}>
        <button class="crewbtn" aria-current={isCrew(c.id) ? 'page' : undefined} onclick={() => go({ k: 'crew', id: c.id, tab: 'chat' })}>
          <span class="line">
            <span class="face"><Avatar crew={c} size={30} /><span class="dot {st}"></span></span>
            <span class="name">{c.name}<span class="sr-only">, {st}</span></span>
            <span class="chip">{c.preset}</span>
            <span class="grow"></span>
            {#if desk && desk.unread > 0}<span class="badge">{desk.unread}<span class="sr-only"> unread</span></span>{/if}
          </span>
          {#if summary(c.id)}<span class="sub summary">{summary(c.id)}</span>{/if}
          {#if !doing.length}
            {#if desk?.status === 'working' || desk?.status === 'waiting'}
              <span class="sub {desk.status}">{desk.activity || statusLabel(desk)}</span>
            {:else if problemOf(desk)}
              <span class="sub error">{problemOf(desk)}</span>
            {:else if desk?.preview}
              <span class="preview">{desk.preview}</span>
            {/if}
          {/if}
        </button>
        <!-- Pinned jobs, and a failed one until its chat is opened. -->
        {#each [...jobs.filter((j) => j.pinned && j.column === 'backlog'), ...jobs.filter((j) => (j.pinned || (j.failed && j.error_seen === false)) && (j.column === 'done' || j.column === 'review'))] as j (j.id)}
          <button class="jobline pinned" class:open={!!j.worker && isWs(j.worker)} class:error={!!problemOf(wsById(j.worker)) || j.failed}
            aria-current={!!j.worker && isWs(j.worker) ? 'page' : undefined}
            title={j.column === 'backlog' ? 'Pinned: open the board (right click or Shift+F10: more)' : 'Pinned: open its chat (right click or Shift+F10: more)'}
            oncontextmenu={(e) => openMenu(e, j, c.id)} onkeydown={(e) => menuKey(e, j, c.id)}
            onclick={() => { if (j.column === 'backlog') go({ k: 'crew', id: c.id, tab: 'board' }); else if (j.worker) go({ k: 'ws', id: j.worker }) }}
          ><span class="clamp">{j.pinned ? '📌' : '⚠'} {j.title} · {j.column === 'backlog' ? 'in backlog' : problemOf(wsById(j.worker)) || (j.failed ? 'did not finish' : j.column === 'review' ? 'to review' : 'done')}</span></button>
        {/each}
        {#each doing as j (j.id)}
          {@const w = wsById(j.worker)}
          <button class="jobline {problemOf(w) ? 'error' : (w?.status ?? '')}" class:open={!!j.worker && isWs(j.worker)}
            aria-current={!!j.worker && isWs(j.worker) ? 'page' : undefined}
            oncontextmenu={(e) => openMenu(e, j, c.id)} onkeydown={(e) => menuKey(e, j, c.id)}
            title="Open its chat (right click or Shift+F10: more)"
            onclick={() => { if (j.worker) go({ k: 'ws', id: j.worker }); else go({ k: 'crew', id: c.id, tab: 'board' }) }}><span class="clamp">{j.pinned ? '📌' : '↳'} {j.title}{problemOf(w) ? ' · ' + problemOf(w) : w?.activity ? ' · ' + w.activity : ''}</span></button>
        {/each}
      </div>
    {:else}
      <p class="none">Hire a crew member to hand out work.</p>
    {/each}
    {#if gone.length}
      <button class="ghost small gone" onclick={() => (showGone = !showGone)}>{showGone ? '▾' : '▸'} Let go ({gone.length})</button>
      {#if showGone}
        {#each gone as c (c.id)}
          <button class="item" class:active={isCrew(c.id)} aria-current={isCrew(c.id) ? 'page' : undefined} onclick={() => go({ k: 'crew', id: c.id, tab: 'report' })}>
            <div class="line"><span class="face faded"><Avatar crew={c} size={26} /></span><span class="name muted">{c.name}</span><span class="chip">let go</span></div>
          </button>
        {/each}
      {/if}
    {/if}
    {#if crews.length}
      <button class="item small-item" class:active={active({ k: 'board' })} aria-current={active({ k: 'board' }) ? 'page' : undefined} onclick={() => go({ k: 'board' })}>
        <div class="line"><span class="icon">▦</span> Team board</div>
      </button>
    {/if}
  {/snippet}
  {#snippet reviewsSection()}
    <div class="section">
      <h2 class="eyebrow">Reviews</h2>
      <span class="grow"></span>
      <!-- Auto review: Slack and Teams are checked for PRs you are asked to review. -->
      <button class="ghost small switch" class:on={s.settings?.review_inbox} aria-pressed={!!s.settings?.review_inbox}
        title={s.settings?.review_inbox ? 'Auto review is on: awak looks in Slack and Teams for PRs you are asked to review and starts each here, answering in that thread. Click to turn it off.' : 'Auto review is off. Click to have awak look in Slack and Teams for PRs you are asked to review, and start each here.'}
        onclick={toggleAuto}><i></i>Auto</button>
      <button class="ghost small" onclick={() => (reviewUrl = reviewUrl === null ? '' : null)}>+ Review</button>
    </div>
    <div class="conns">
      <span class="conn {s.slackConnector === true ? 'c-ok' : s.slackConnector === false ? 'c-bad' : 'c-off'}"
        title={s.slackConnector === true ? 'The Slack connector is connected: agents read and post in Slack with it.' : s.slackConnector === false ? 'The Slack connector is not connected: connect Slack at claude.ai (Settings → Connectors) for your account.' : 'Slack connector: not seen yet (it shows once a chat starts).'}><i></i>Slack</span>
      <button class="conn {conn('Teams', 'Teams Activity').cls}" title={conn('Teams', 'Teams Activity').tip} onclick={testConnections}><i></i>Teams</button>
      <span class="grow"></span>
      <button class="conn" title="Reconnect Teams: a new Teams tab in Chrome (when Teams is stuck loading)" aria-label="Reconnect Teams" onclick={async () => { toast({ ws: null, title: 'Reconnecting Teams', body: 'A new Teams tab in Chrome…' }); const r = await run(api('POST', '/api/browser/reset', {}), "Couldn't reconnect Teams"); if (r !== undefined) toast({ ws: null, title: 'Teams reconnected', body: 'A new Teams tab, loaded.' }) }}>↻</button>
      <button class="conn" disabled={testing} onclick={testConnections}>{testing ? 'Testing…' : 'Test connections'}</button>
    </div>
    {#if testing && s.browserStep}<div class="signin" style="color: var(--green)"><span>{s.browserStep}</span></div>{/if}
    {#if reviewUrl !== null}
      <form class="reviewbox" onsubmit={startReview}>
        <!-- svelte-ignore a11y_autofocus -->
        <input bind:value={reviewUrl} placeholder="Pull request link" aria-label="Pull request link" autocomplete="off" autofocus />
        <div class="reviewline">
          <input bind:value={reviewReply} placeholder="Slack/Teams link (optional)" aria-label="Slack or Teams link to answer in (optional)" autocomplete="off" />
          <button class="primary small">Review</button>
        </div>
      </form>
    {/if}
    {#snippet reviewItem(r: Review)}
      <!-- Its chat waiting on you (a permission, a question) rings, as a workspace does; at work, what it does. -->
      {@const w = wsById(r.workspace)}
      {@const asks = w?.status === 'waiting'}
      {@const ring = rings(r)}
      <!-- Two lines, unless it is the open one or unfolded. -->
      {@const full = isOpenReview(r) || !!reviewOpen[r.url]}
      <!-- One box around a review and its buttons, so it is plain whose they are. -->
      <div class="reviewrow" class:active={!!r.workspace && isWs(r.workspace)} class:ring>
        <div class="head">
        <button class="item" class:active={!!r.workspace && isWs(r.workspace)} aria-current={!!r.workspace && isWs(r.workspace) ? 'page' : undefined} onclick={() => openReview(r)}>
          <div class="line">
            <span class="rmark {asks ? 'asks' : r.state}">{REVIEW_STATE[r.state][0]}</span>
            <span class="name">{r.repo.split('/').pop()}#{r.number}</span>
            <span class="grow"></span>
            {#if w && w.unread > 0}<span class="badge">{w.unread}</span>{/if}
          </div>
          {#if !full && !ring && w?.status === 'working' && w.activity}
            <div class="rstate reviewing one">{w.activity}</div>
          {:else if !full && !ring && problemOf(w)}
            <div class="rstate error one">{problemOf(w)}</div>
          {:else}
            <div class="rstate {r.paused ? 'closed' : ring ? 'asks' : r.state}" class:one={!full}>{r.paused ? 'paused' : asks && w ? statusLabel(w) : reviewLabel(r)}</div>
          {/if}
          {#if full && (r.title || r.author)}<div class="preview">{r.title}{r.author ? ` · ${r.author}` : ''}</div>{/if}
          {#if full || ring}
          {#if r.run && !r.run.link}<div class="sub">{runLabel(r.run)}</div>{/if}
          {#if r.run?.note && (runAsks(r) || r.run.on === 'local')}<div class="sub" class:waiting={runAsks(r)}>{r.run.note}</div>{/if}
          {#if r.hold}<div class="sub waiting">{r.hold}</div>{/if}
          {#if w && (w.status === 'working' || (w.status === 'waiting' && w.activity))}
            <div class="sub {w.status}">{w.activity || statusLabel(w)}</div>
          {:else if problemOf(w)}
            <div class="sub error">{problemOf(w)}</div>
          {/if}
          {/if}
        </button>
        {#if !isOpenReview(r)}
          <button class="ghost small x unfold" aria-expanded={full} aria-label="{full ? 'Less' : 'More'} about {r.repo.split('/').pop()}#{r.number}" title={full ? 'Show less' : 'Title, author, why it waits, and its buttons'} onclick={() => (reviewOpen[r.url] = !reviewOpen[r.url])}>{full ? '▾' : '▸'}</button>
        {/if}
        </div>
        {#if full || needsOk(r) || (runAsks(r) && !r.dismissed)}
        <!-- Its buttons below, so the text has the full width: first what it asks of you, then the small controls. -->
        <div class="under">
          {#if runAsks(r) && !r.dismissed}
            <div class="asksrow">
              <button class="small primary" onclick={() => run(api('POST', '/api/reviews/jenkins', { url: r.url }), "Couldn't try Jenkins again")}>Try Jenkins again</button>
              <button class="small ghost" onclick={() => run(api('POST', '/api/reviews/local', { url: r.url }), "Couldn't start the review")}>Review locally</button>
            </div>
          {/if}
          {#if needsOk(r)}
            <div class="asksrow">
              <button class="small primary" title="You looked: its chat approves it and posts the verdict" onclick={async () => { const w = await run(api<any>('POST', '/api/reviews/ok', { url: r.url }), "Couldn't approve"); if (w?.id) go({ k: 'ws', id: w.id }) }}>OK to approve</button>
              <button class="small ghost" title="Not approved: to History, nothing posted" onclick={() => run(api('POST', '/api/reviews/skip', { url: r.url }), "Couldn't skip it")}>Don't approve</button>
            </div>
          {/if}
          {#if full}
          {#if open(r)}
            {#if r.paused}
              <button class="ghost small x" title="Resume: watched again, and a review under way goes on" aria-label="Resume review" onclick={() => run(api('POST', '/api/reviews/resume', { url: r.url }), "Couldn't resume the review")}>▶</button>
            {:else}
              <button class="ghost small x" title="Pause: its chat stops, and awak does not watch the PR until resumed" aria-label="Pause review" onclick={() => run(api('POST', '/api/reviews/pause', { url: r.url }), "Couldn't pause the review")}>⏸</button>
            {/if}
            <button class="ghost small x danger" title="End review: not wanted. Its chat stops, nothing more is done, and it goes to History" aria-label="End review" onclick={async () => { if (await confirmAsk({ title: `End the review of ${r.repo.split('/').pop()}#${r.number}?`, body: 'Its chat stops and nothing more is done for it. It goes to History.', confirm: 'End review', cancel: 'Keep reviewing', danger: true })) run(api('POST', '/api/reviews/stop', { url: r.url }), "Couldn't end the review") }}>■</button>
          {/if}
          {#if !open(r)}
            <button class="ghost small x" title="Review again: back on the list, reviewed in its chat" aria-label="Review again" onclick={async () => { const w = await run(api<any>('POST', '/api/reviews/again', { url: r.url }), "Couldn't start the review again"); if (w?.id) go({ k: 'ws', id: w.id }) }}>↻</button>
          {/if}
          <button class="ghost small x" title="Remove from list (kept in the log)" aria-label="Remove from list" onclick={() => run(api('POST', '/api/reviews/dismiss', { url: r.url }), "Couldn't remove it")}>×</button>
          {/if}
          {#if r.run?.link}<a class="runlink small" href={r.run.link} target="_blank" rel="noopener noreferrer" title="The review's run on Jenkins">{runLabel(r.run)} ↗</a>{/if}
        </div>
        {/if}
      </div>
    {/snippet}
    {#each fewReviews as r (r.url)}
      {@render reviewItem(r)}
    {:else}
      {#if reviewUrl === null}<p class="none">+ Review a PR: approved once nothing blocks, checked again when the author pushes fixes.</p>{/if}
    {/each}
    {#if moreReviews.length}
      {#if allReviews}{#each moreReviews as r (r.url)}{@render reviewItem(r)}{/each}{/if}
      <button class="ghost small gone" aria-expanded={allReviews} onclick={() => (allReviews = !allReviews)}>{allReviews ? '▾ Show fewer' : `▸ ${moreReviews.length} more`}</button>
    {/if}
    {#if oldReviews.length}
      <button class="ghost small gone" onclick={() => (showOldReviews = !showOldReviews)}>{showOldReviews ? '▾' : '▸'} History ({oldReviews.length})</button>
      {#if showOldReviews}
        {#each oldReviews as r (r.url)}{@render reviewItem(r)}{/each}
      {/if}
    {/if}
  {/snippet}
  {#snippet repliesSection()}
    <!-- Auto replies to mentions: those waiting for you, and the page with them all. -->
    <button class="item small-item" class:active={active({ k: 'replies' })} aria-current={active({ k: 'replies' }) ? 'page' : undefined} onclick={() => go({ k: 'replies' })}>
      <div class="line" class:asks={toApprove > 0}>💬 Replies{toApprove ? ` · ${toApprove} to approve` : ''}</div>
    </button>
  {/snippet}
  {#snippet chatsSection()}
    {#each [...reviewChats, ...plain] as w (w.id)}
      {@const wl = watchStatus(w.id)}
      {@const next = s.watches.filter((x) => x.workspace === w.id && x.next).map((x) => x.next!).sort()[0]}
      {@const looking = wl && (w.status === 'idle' || w.status === 'stopped')}
      <!-- Two lines; the rest is in the tip. -->
      <div class="ownchat">
        <button class="item" class:active={isWs(w.id)} aria-current={isWs(w.id) ? 'page' : undefined} class:ring={w.status === 'waiting'} title={[wl?.[0], w.preview].filter(Boolean).join('\n')} onclick={() => go({ k: 'ws', id: w.id })}>
          <div class="line">
            <span class="dot {looking ? 'look-' + wl[1] : w.status}" title={looking ? wl[0] : statusLabel(w)}></span>
            {#if isConcierge(w)}<img class="concierge" src="/api/avatar/concierge" alt="" /><span class="name">Concierge</span><span class="muted small">inbox</span>{:else}<span class="name">{w.name}</span>{/if}
            {#if w.remote_control}<span class="rcmark" title={w.remote_url && w.status !== 'stopped' && w.status !== 'error' ? 'Remote Control connected' : 'Remote Control'}><i class:ok={!!w.remote_url && w.status !== 'stopped' && w.status !== 'error'}></i>📱</span>
            {:else if w.kind === 'terminal'}<span class="chip">tty</span>{/if}
            <span class="grow"></span>
            {#if w.unread > 0}<span class="badge">{w.unread}</span>{/if}
          </div>
          {#if wl?.[1] === 'problem'}<div class="rstate error">⚠ {wl[0]}</div>
          {:else if w.status === 'waiting' || w.status === 'working'}<div class="rstate one {w.status === 'waiting' ? 'asks' : 'reviewing'}">{w.activity || statusLabel(w)}</div>
          {:else if w.problem}<div class="rstate error">{w.problem}</div>
          {:else if wl}<div class="rstate one" class:approved={wl[1] === 'checking'}>{wl[1] === 'waiting' && next ? `Next check ${new Date(next).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}` : wl[0]}</div>
          {:else if w.preview}<div class="rstate one">{w.preview}</div>{/if}
        </button>
        {#if wl}<button class="ghost small" title="Check now" aria-label="Check now" onclick={() => run(api('POST', `/api/workspaces/${w.id}/watch-now`, {}), "Couldn't check now")}>↻</button>{/if}
      </div>
    {/each}
  {/snippet}

  <nav>
    <!-- The sections in the user's order (Settings → Sidebar). -->
    {#each sidebarOrder(s.settings?.sidebar_order) as key (key)}
      {#if key === 'crew'}{@render crewSection()}
      {:else if key === 'reviews'}{@render reviewsSection()}
      {:else if key === 'replies'}{@render repliesSection()}
      {:else}{@render chatsSection()}{/if}
    {/each}
    <!-- Plugins: each one's pages, then its section and items. -->
    {#each pluginsInOrder().filter((p) => p.status === 'running') as p, i (p.name)}
      {#if i === 0}<h2 class="phead eyebrow">Plugins</h2>{/if}
      {@const c = p.info?.contributes ?? {}}
      {#each c.pages ?? [] as pg (pg.id)}
        <button class="pl" class:on={s.view.k === 'plugin' && s.view.plugin === p.name && s.view.page === pg.id} aria-current={s.view.k === 'plugin' && s.view.plugin === p.name && s.view.page === pg.id ? 'page' : undefined} onclick={() => go({ k: 'plugin', plugin: p.name, page: pg.id })}>{pg.icon || '▸'} {pg.title ?? pg.id}</button>
      {/each}
      {#if c.sidebar?.title}
        <div class="ptitle">{c.sidebar.title}</div>
        {#each p.sidebar as it}
          {#if it.url}
            <a class="pitem" href={it.url} target="_blank" rel="noopener noreferrer"><span style="color: {pluginColor(it.status ?? '')}">●</span> {it.title}{#if it.subtitle}<small>{it.subtitle}</small>{/if}</a>
          {:else}
            <button class="pitem" disabled={!c.pages?.[0]} title={c.pages?.[0] ? undefined : `${p.name} has no page to open this in`} onclick={() => c.pages?.[0] && go({ k: 'plugin', plugin: p.name, page: c.pages[0].id })}><span style="color: {pluginColor(it.status ?? '')}">●</span> {it.title}{#if it.subtitle}<small>{it.subtitle}</small>{/if}</button>
          {/if}
        {:else}
          <div class="pitem muted">Nothing yet.</div>
        {/each}
      {/if}
    {/each}
  </nav>

  <footer>
    <Update />
    {#if teamsOut}
      <div class="signin"><span>Teams: the Chrome extension is not connected.</span><button class="small ghost" onclick={() => go({ k: 'settings' })}>How…</button></div>
    {/if}
    {#if s.accounts.length > 1 && (measured.length || s.forecasts?.day)}
      <div class="usage" title="Plan used per account: the 5-hour window and the week">
        {#if measured.length <= 2}
          {#each measured as a (a.id)}{@render bars(a)}{/each}
        {:else}
          <!-- One line each, by agent; a click opens the full bars. -->
          <div class="plans">
            <div class="planrow"><span class="who"></span><span class="mini one">5 h</span><span class="mini one">week</span></div>
            {#each planGroups as g (g.agent)}
              {@const left = g.list.filter((a) => !planOut(a.id)).length}
              {@const warn = foldedPlans.includes(g.agent) && g.list.some((a) => planShort(a.id))}
              {#if planGroups.length > 1}
                <button class="planhead" aria-expanded={!foldedPlans.includes(g.agent)} onclick={() => foldPlans(g.agent)}>
                  <b>{foldedPlans.includes(g.agent) ? '▸' : '▾'} {AGENTS[g.agent]}</b>
                  <span class:none={!left}>{warn ? '⚠ ' : ''}{left === g.list.length ? left : left ? `${left} of ${g.list.length} have plan left` : 'none has plan left'}</span>
                </button>
              {/if}
              {#if planGroups.length < 2 || !foldedPlans.includes(g.agent)}
                {#each g.list as a (a.id)}
                  {@const out = planOut(a.id)}
                  <button class="planrow" data-plan={a.id} aria-expanded={!!openPlans[a.id]} title="{a.name}: show when it resets" onclick={() => (openPlans[a.id] = !openPlans[a.id])}>
                    {#if openPlans[a.id]}{@render bars(a)}
                    {:else}
                      {@const short = planShort(a.id)}
                      <span class="who">{#if short}<small class="short" title="Runs out before it resets, at this pace">⚠ </small>{/if}{a.name}</span>
                      {#if out}<span class="none">{out.replace('resets', 'back')}</span>
                      {:else}{@render mini(s.usages[a.id]?.five_hour)}{@render mini(s.usages[a.id]?.seven_day)}{/if}
                    {/if}
                  </button>
                {/each}
              {/if}
            {/each}
          </div>
        {/if}
        {@render dayBudget()}
      </div>
    {:else if s.usage?.five_hour || s.usage?.seven_day}
      <div class="usage" title="How much of your Claude plan is used">
        {#if s.usage?.five_hour}
          <div class="meter" title={resets(s.usage.five_hour)}>
            <span>5 h</span><div class="bar"><i class={level(pct(s.usage.five_hour))} style="width: {pct(s.usage.five_hour)}%"></i></div><span>{pct(s.usage.five_hour)}%</span>
          </div>
        {/if}
        {#if s.usage?.seven_day}
          <div class="meter" title={resets(s.usage.seven_day)}>
            <span>week</span><div class="bar"><i class={level(pct(s.usage.seven_day))} style="width: {pct(s.usage.seven_day)}%"></i></div><span>{pct(s.usage.seven_day)}%</span>
          </div>
        {/if}
        {@render forecast('default')}
        {@render dayBudget()}
      </div>
    {/if}
    {#snippet mini(w: [number, number] | null | undefined)}
      <span class="mini">{#if w}<i class="bar"><i class={level(pct(w))} style="width: {pct(w)}%"></i></i>{pct(w)}%{/if}</span>
    {/snippet}
    {#snippet bars(a: Account)}
          {@const u = s.usages[a.id]?.five_hour}
          {@const wk = s.usages[a.id]?.seven_day}
          {@const tags = windowTags(a.id)}
          <div class="acct-usage">
            {#if !u && wk && (a.agent ?? 'claude') !== 'claude'}
              <!-- One long window only (Codex's Free plan). -->
              <div class="line"><span class="who">{a.name} · {tags[1]}</span><span>{`${pct(wk)}%${resets(wk) ? ' · ' + resets(wk) : ''}`}</span></div>
              <div class="bar"><i class={level(pct(wk))} style="width: {pct(wk) ?? 0}%"></i></div>
            {:else}
              <div class="line"><span class="who">{a.name} · {tags[0]}</span><span>{u ? `${pct(u)}%${resets(u) ? ' · ' + resets(u) : ''}` : '–'}</span></div>
              <div class="bar"><i class={level(pct(u))} style="width: {pct(u) ?? 0}%"></i></div>
              <div class="line small"><span>{tags[1]}</span><span>{wk ? `${pct(wk)}%${resets(wk) ? ' · ' + resets(wk) : ''}` : '–'}</span></div>
              <div class="bar thin"><i class={level(pct(wk))} style="width: {pct(wk) ?? 0}%"></i></div>
            {/if}
            {@render forecast(a.id)}
          </div>
    {/snippet}
    {#snippet forecast(id: string)}
      <!-- A window that runs out before it resets, at the current pace. -->
      {@const f = s.forecasts?.accounts.find((a) => a.id === id)?.windows.find(shortOfReset)}
      {#if f}<div class="forecast">⚠ {f.tag} {f.at ? `${f.target < 0.985 ? `reaches its ${Math.round(f.target * 100)}% cap` : 'runs out'} ${whenAt(f.at)} at this pace` : 'at its cap'}</div>{/if}
    {/snippet}
    {#snippet dayBudget()}
      {#if s.forecasts?.day}<div class="forecast" class:calm={s.forecasts.day.outlook !== 'runs_out' && s.forecasts.day.outlook !== 'at_cap'}>Day budget · {s.forecasts.day.text}</div>{/if}
    {/snippet}
    <div class="links">
      <button class="ghost small" class:on={active({ k: 'schedules' })} aria-current={active({ k: 'schedules' }) ? 'page' : undefined} onclick={() => go({ k: 'schedules' })}>⏱ Schedules</button>
      <!-- Knowledge holds Skills too: a skill waiting to be saved shows here and opens there. -->
      <button class="ghost small" class:on={active({ k: 'knowledge' }) || active({ k: 'skills' }) || active({ k: 'playbooks' })} class:due={s.skillDrafts.length > 0} aria-current={active({ k: 'knowledge' }) || active({ k: 'skills' }) || active({ k: 'playbooks' }) ? 'page' : undefined} onclick={() => go({ k: s.skillDrafts.length ? 'skills' : 'knowledge' })} title={s.skillDrafts.length ? `${s.skillDrafts.length} skill draft${s.skillDrafts.length === 1 ? '' : 's'} to save` : undefined}>⌕ Knowledge{s.skillDrafts.length ? ` · ${s.skillDrafts.length}` : ''}</button>
      <button class="ghost small" class:on={active({ k: 'usage' })} aria-current={active({ k: 'usage' }) ? 'page' : undefined} onclick={() => go({ k: 'usage' })}>◔ Usage</button>
      <button class="ghost small" class:on={active({ k: 'settings' })} aria-current={active({ k: 'settings' }) ? 'page' : undefined} onclick={() => go({ k: 'settings' })}>⚙ Settings</button>
    </div>
  </footer>
</aside>

<svelte:window onclick={() => (menu = null)} onkeydown={(e) => e.key === 'Escape' && menu && closeMenu()} />
{#if menu}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="ctx" style:left="{menu.x}px" style:top="{menu.y}px" role="menu" aria-label={`Job: ${menu.job.title}`} bind:this={menuEl} onkeydown={menuNav}>
    <button role="menuitem" onclick={() => menuAct('open')}>Open</button>
    <button role="menuitem" onclick={() => menuAct('pin')}>{menu.job.pinned ? 'Unpin from sidebar' : '📌 Pin to sidebar'}</button>
    <button role="menuitem" onclick={() => menuAct('rename')}>Rename…</button>
    {#each s.crews.filter((c) => !c.archived_at && c.id !== menu?.job.crew) as c (c.id)}<button role="menuitem" onclick={() => moveTo(c.name)}>Move to {c.name}</button>{/each}
  </div>
{/if}

<style>
  .concierge {
    width: 22px;
    height: 22px;
    border-radius: 50%;
  }
  .ctx {
    position: fixed;
    z-index: 50;
    display: flex;
    flex-direction: column;
    min-width: 180px;
    padding: 4px;
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: 0 8px 24px var(--shadow-pop);
  }
  .ctx button {
    background: transparent;
    border: none;
    text-align: left;
    padding: 7px 10px;
  }
  .ctx button:hover {
    background: var(--panel);
  }
  aside {
    outline: none;
    background: var(--panel);
    border-right: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    min-height: 52px;
    border-bottom: 1px solid var(--border);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
  }
  .brand img {
    width: 24px;
  }
  .host {
    font-size: var(--fs-xs);
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .conn {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--red);
    flex: none;
  }
  .conn.on {
    background: var(--green);
  }
  nav {
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
    flex: 1;
    padding: 4px 6px 12px;
  }
  .section {
    display: flex;
    align-items: center;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--muted);
    padding: 12px 8px 4px;
  }
  .section h2,
  h2.phead {
    font: inherit;
    font-size: var(--fs-xs);
    font-weight: 600;
    margin: 0;
  }
  .asks { color: var(--orange); }
  .signin { display: flex; align-items: center; gap: 6px; padding: 0 8px 4px; font-size: var(--fs-xs); color: var(--orange); }
  .signin span { flex: 1; }
  .conns { display: flex; align-items: center; gap: 2px; padding: 0 8px 4px; }
  .conns .grow { flex: 1; }
  .conns .conn { display: inline-flex; align-items: center; gap: 5px; width: auto; height: auto; min-height: 24px; padding: 2px 8px; margin: 0; border: 0; border-radius: 6px; background: none; color: var(--fg); font-size: var(--fs-xs); line-height: 1.4; }
  .conns .conn:hover { background: var(--panel2); }
  @media (pointer: coarse) {
    .conns .conn { min-height: 36px; }
  }
  .conns .conn i { display: inline-block; flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
  .conns .conn.c-ok i { background: var(--green); }
  .conns .conn.c-bad i { background: var(--red); }
  .conns .conn.c-wait i { background: var(--orange); }
  .ownchat { display: flex; align-items: center; gap: 4px; }
  .ownchat > .item { flex: 1; min-width: 0; }
  .dot.look-checking { background: var(--green); }
  .dot.look-waiting { background: var(--blue); }
  .dot.look-problem { background: var(--red); }
  .section button {
    text-transform: none;
    letter-spacing: 0;
    color: var(--accent);
  }
  .item {
    display: block;
    width: 100%;
    text-align: left;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 8px 10px;
    margin-bottom: 2px;
    min-height: 0;
  }
  .item:hover {
    background: var(--hover);
  }
  .item:active {
    background: var(--press);
  }
  .item.active {
    background: var(--panel2);
    border-color: var(--border);
  }
  /* A crew member: their row opens their chat; job lines under it open the job's. */
  .crewitem:hover {
    background: transparent;
  }
  .crewitem.active:hover {
    background: var(--panel2);
  }
  .crewbtn {
    display: block;
    width: 100%;
    text-align: left;
    background: transparent;
    border: 0;
    border-radius: 6px;
    padding: 0;
    min-height: 0;
  }
  .crewbtn:hover {
    background: transparent;
  }
  .crewitem:has(> .crewbtn:hover):not(.active) {
    background: var(--hover);
  }
  .crewbtn .line,
  .crewbtn .sub,
  .crewbtn .preview {
    display: flex;
  }
  .crewbtn .sub,
  .crewbtn .preview {
    display: -webkit-box;
  }
  .jobline {
    display: block;
    width: calc(100% - 17px);
    margin: 3px 0 0 17px;
    padding: 1px 4px;
    text-align: left;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 6px;
    min-height: 0;
    font-size: var(--fs-sm);
    color: var(--muted);
  }
  .jobline .clamp {
    display: -webkit-box;
    -webkit-line-clamp: 1;
    line-clamp: 1;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .jobline:hover {
    background: var(--panel2);
  }
  .jobline.open {
    background: var(--panel2);
    border-color: var(--border);
  }
  .jobline.pinned {
    color: var(--green);
  }
  .jobline.working {
    color: var(--blue);
  }
  .jobline.waiting {
    color: var(--orange);
  }
  .jobline.error {
    color: var(--red);
  }
  .item.ring {
    border-color: var(--orange);
    box-shadow: 0 0 0 1px var(--orange) inset;
  }
  .line {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .summary {
    color: var(--orange);
  }
  .gone {
    color: var(--muted);
    margin: 2px 4px;
  }
  .faded {
    opacity: 0.55;
  }
  .face {
    position: relative;
    flex: none;
  }
  .face .dot {
    position: absolute;
    right: -1px;
    bottom: -1px;
    border: 2px solid var(--panel);
    width: 11px;
    height: 11px;
  }
  .icon {
    width: 9px;
    text-align: center;
    color: var(--muted);
  }
  .name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .badge {
    background: var(--accent);
    color: var(--on-accent);
    font-size: var(--fs-xs);
    font-weight: 700;
    border-radius: 9px;
    padding: 0 6px;
    min-width: 18px;
    text-align: center;
  }
  .meta {
    display: flex;
    gap: 8px;
    font-size: var(--fs-xs);
    color: var(--muted);
    margin: 3px 0 0 17px;
    white-space: nowrap;
    overflow: hidden;
  }
  .branch {
    color: var(--purple);
  }
  .path {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .preview,
  .sub {
    font-size: var(--fs-sm);
    color: var(--muted);
    margin: 3px 0 0 17px;
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
  }
  .sub {
    -webkit-line-clamp: 1;
    line-clamp: 1;
  }
  /* The job whose chat is open. */
  .sub.open {
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .sub.working {
    color: var(--blue);
  }
  .sub.waiting {
    color: var(--orange);
  }
  .sub.error {
    color: var(--red);
  }
  .none {
    color: var(--muted);
    padding: 4px 10px;
    margin: 0;
    font-size: 13px;
  }
  footer {
    border-top: 1px solid var(--border);
    padding: 8px 10px max(8px, env(safe-area-inset-bottom));
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .links {
    flex-wrap: wrap;
    display: flex;
    gap: 4px;
  }
  .links .on {
    color: var(--accent);
  }
  .phead {
    padding: 12px 10px 2px;
    color: var(--muted);
  }
  .pl {
    display: block;
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    padding: 4px 10px;
    font: inherit;
    font-size: 13px;
    color: var(--fg);
    border-radius: 6px;
    cursor: pointer;
  }
  .pl.on,
  .pl:hover {
    background: var(--panel2);
  }
  .ptitle {
    padding: 6px 10px 0;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--muted);
  }
  .pitem {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    width: 100%;
    text-align: left;
    background: none;
    border: none;
    padding: 2px 8px 2px 18px;
    font: inherit;
    font-size: var(--fs-sm);
    color: var(--fg);
    text-decoration: none;
    cursor: pointer;
  }
  .pitem small {
    color: var(--muted);
    font-size: var(--fs-xs);
  }
  .links .due {
    color: var(--orange);
  }
  .usage {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .meter {
    display: grid;
    grid-template-columns: 34px 1fr 34px;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .plans {
    display: flex;
    flex-direction: column;
    max-height: 260px;
    overflow-y: auto;
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .planhead,
  .planrow {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    padding: 3px 0;
    border: 0;
    background: none;
    color: inherit;
    font-size: inherit;
    text-align: left;
  }
  .planhead {
    justify-content: space-between;
  }
  .planrow > .who {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--fg);
  }
  .planrow .short {
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .planrow > :global(.acct-usage) {
    flex: 1;
  }
  .plans .none {
    color: var(--red);
  }
  .mini {
    display: grid;
    grid-template-columns: 34px 30px;
    align-items: center;
    gap: 4px;
    width: 68px;
  }
  .mini.one {
    display: block;
  }
  .mini i {
    display: block;
  }
  .acct-usage {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: var(--fs-xs);
    color: var(--muted);
    margin-bottom: 4px;
  }
  .acct-usage .line {
    display: flex;
    justify-content: space-between;
    gap: 6px;
  }
  .acct-usage .line.small {
    font-size: var(--fs-xs);
  }
  .forecast {
    font-size: var(--fs-xs);
    color: var(--orange);
  }
  .forecast.calm {
    color: var(--muted);
  }
  .acct-usage .who {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .bar.thin {
    height: 3px;
  }
  .bar i.orange {
    background: var(--orange);
  }
  .bar i.red {
    background: var(--red);
  }
  .bar {
    height: 5px;
    background: var(--panel2);
    border-radius: 3px;
    overflow: hidden;
  }
  .bar i {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .reviewbox { display: flex; flex-direction: column; gap: 4px; padding: 0 8px 6px; }
  .reviewline { display: flex; gap: 6px; }
  .reviewbox input { flex: 1; min-width: 0; }
  .reviewrow { display: flex; flex-direction: column; margin-bottom: 6px; border: 1px solid var(--border); border-radius: 8px; }
  .reviewrow .head { display: flex; align-items: flex-start; }
  .reviewrow .unfold { flex: none; margin: 6px 4px 0 0; }
  .reviewrow.active { background: var(--panel2); }
  .reviewrow.ring { border-color: var(--orange); box-shadow: 0 0 0 1px var(--orange); }
  .reviewrow .under { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; padding: 0 10px 8px 28px; }
  .reviewrow .asksrow { flex-basis: 100%; display: flex; flex-wrap: wrap; gap: 4px; }
  .runlink { color: var(--blue); }
  .reviewrow .item { flex: 1; min-width: 0; margin-bottom: 0; }
  .reviewrow .item.active { background: transparent; border-color: transparent; }
  .reviewrow .x { opacity: 0.6; border-color: transparent; min-width: 24px; min-height: 24px; }
  .reviewrow:hover .x, .reviewrow:focus-within .x { opacity: 1; }
  @media (pointer: coarse) {
    .reviewrow .x { opacity: 1; min-height: 36px; min-width: 36px; }
  }
  .reviewrow .x.danger { color: var(--red); }
  .rmark.reviewing, .rstate.reviewing { color: var(--blue); }
  .rmark.waiting_fix, .rstate.waiting_fix, .rmark.waiting, .rstate.waiting { color: var(--orange); }
  .rmark.approved, .rstate.approved { color: var(--green); }
  .rmark.asks, .rstate.asks { color: var(--orange); }
  .rstate { font-size: var(--fs-xs); color: var(--muted); overflow-wrap: anywhere; }
  .rstate.error { color: var(--red); }
  .rstate.one { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; overflow-wrap: normal; }
  .rcmark { font-size: var(--fs-xs); display: inline-flex; align-items: center; gap: 3px; }
  .rcmark i { width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
  .rcmark i.ok { background: var(--green); }
  /* A phone (or any touch screen): job rows big enough to tap. */
  @media (pointer: coarse), (max-width: 640px) {
    .jobline .clamp {
      -webkit-line-clamp: 2;
      line-clamp: 2;
    }
    .jobline {
      width: calc(100% - 2px);
      min-height: 44px;
      margin: 4px 0 4px 2px;
      padding: 12px 12px;
      border: 1px solid var(--border);
      border-radius: var(--r-lg);
      background: var(--panel2);
      font-size: 15px;
      line-height: 1.3;
    }
    .jobline.open {
      border-color: var(--accent);
    }
  }
  .navbtns { display: inline-flex; gap: 2px; }
  .navbtns button { padding: 0; min-width: 28px; min-height: 28px; display: inline-grid; place-items: center; }
  .closenav { display: none; padding: 0 10px; min-height: 32px; }
  @media (max-width: 560px) {
    .closenav { display: inline-block; }
  }
</style>
