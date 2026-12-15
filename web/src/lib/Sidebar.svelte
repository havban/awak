<script lang="ts">
  import { pluginColor, pluginsInOrder, api, toast, watchStatus, crewStatus, go, isConcierge, jobsOf, run, s, shortPath, windowTags, statusLabel, wsById, shortOfReset, whenAt, type Job, type Review, type View, sidebarOrder } from './store.svelte'
  import Avatar from './Avatar.svelte'
  import Update from './Update.svelte'

  const active = (v: View) => JSON.stringify(v) === JSON.stringify(s.view)
  const isWs = (id: string) => s.view.k === 'ws' && s.view.id === id
  const isCrew = (id: string) => s.view.k === 'crew' && s.view.id === id

  const crews = $derived(s.crews.filter((c) => !c.archived_at))
  const gone = $derived(s.crews.filter((c) => c.archived_at))
  let showGone = $state(false)
  function summary(id: string): string {
    const js = jobsOf(id)
    const n = (c: string) => js.filter((j) => j.column === c).length
    return [n('doing') && `${n('doing')} working`, n('backlog') && `${n('backlog')} queued`]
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
  const currentReviews = $derived(shownReviews.filter(open))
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
    if (!s.settings?.background_browser) return { cls: 'c-off', tip: 'The background browser is off (Settings): Slack and Teams are not read.' }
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
    const r = await run(api<any>('POST', '/api/browser/connections', {}))
    testing = false
    if (Array.isArray(r)) for (const c of r) tested[c.name] = { ok: c.ok, why: c.why, at: Date.now() }
  }
  /** Auto review on or off (Settings: review requests). */
  async function toggleAuto() {
    if (!s.settings) return
    const on = !s.settings.review_inbox
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, review_inbox: on }))
    if (r !== undefined) s.settings = { ...s.settings, review_inbox: on }
  }
  /** The chats under Reviews that are no single review's: the daily log. */
  const reviewChats = $derived(s.workspaces.filter((w) => w.review && !w.archived && !s.reviews.some((r) => r.workspace === w.id && !r.dismissed)))
  let reviewUrl = $state<string | null>(null)
  let reviewReply = $state('')
  /** On hold with nothing left for the author (every blocking comment
   * resolved, or not waiting for fixes): it waits for the user's OK. */
  const needsOk = (r: Review) => !!r.hold && !r.dismissed && (r.state === 'reviewing' || r.state === 'commented' || (r.state === 'waiting_fix' && !!r.blockers && r.blockers[0] === 0 && r.blockers[1] > 0))
  const reviewLabel = (r: Review) => {
    const base = r.state === 'waiting_fix' && r.blockers && r.blockers[1] > 0 ? `monitoring · ${r.blockers[0]}/${r.blockers[1]} open`
      : r.state === 'waiting' ? `waiting for ${r.waiting_for || 'CI'}` : REVIEW_STATE[r.state][1]
    // Blocking comments still open: the author first, the user after.
    if (needsOk(r)) return 'needs your OK'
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
    const w = await run(api('POST', '/api/reviews', { url, reply_to: reviewReply.trim() || null }))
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
  /** Why a chat could not go on, unless it is at work again. */
  const problemOf = (w: { status: string; problem?: string | null } | undefined | null) =>
    w && w.status !== 'working' && w.status !== 'waiting' ? (w.problem ?? '') : ''
  /** A job's right-click menu in the sidebar: where it opens, and for which job. */
  let menu = $state<{ job: Job; crew: string; x: number; y: number } | null>(null)
  function openMenu(e: MouseEvent, job: Job, crew: string) {
    e.preventDefault()
    e.stopPropagation()
    menu = { job, crew, x: Math.min(e.clientX, window.innerWidth - 200), y: Math.min(e.clientY, window.innerHeight - 140 - 34 * s.crews.length) }
  }
  function openJob(j: Job, crew: string) {
    if (j.column === 'backlog' || !j.worker) go({ k: 'crew', id: crew, tab: 'board' })
    else go({ k: 'ws', id: j.worker })
  }
  async function moveTo(name: string) {
    if (!menu) return
    const { job } = menu
    menu = null
    await run(api('POST', `/api/jobs/${job.id}/move`, { crew: name }))
  }
  async function menuAct(what: 'open' | 'pin' | 'rename') {
    if (!menu) return
    const { job, crew } = menu
    menu = null
    if (what === 'open') openJob(job, crew)
    else if (what === 'pin') await run(api('POST', `/api/jobs/${job.id}/pin`, { pinned: !job.pinned }))
    else {
      const t = prompt('New job title', job.title)
      if (t?.trim()) await run(api('POST', `/api/jobs/${job.id}/rename`, { title: t }))
    }
  }
</script>

<aside>
  <header>
    <span class="brand"><img src="/icon.svg" alt="" /> awak</span>
    <span class="conn" class:on={s.connected} title={s.connected ? `connected to ${s.host}` : 'reconnecting…'}></span>
    <span class="host">{s.host}</span>
    <span class="grow"></span>
    {#if (s.settings?.nav_history ?? 3) > 0}
      <!-- Back and forward: the browser's own history of places. -->
      <span class="navbtns"><button class="ghost small" title="Back" aria-label="Back" onclick={() => history.back()}>‹</button><button class="ghost small" title="Forward" aria-label="Forward" onclick={() => history.forward()}>›</button></span>
    {/if}
    <button class="primary small" onclick={() => go({ k: 'hire' })}>+ Hire</button>
  </header>

  {#snippet crewSection()}
    <div class="section">
      <span>Crew</span>
      <span class="grow"></span>
      <button class="ghost small" onclick={() => go({ k: 'hire' })}>+ Hire</button>
    </div>
    {#each crews as c (c.id)}
      {@const st = crewStatus(c)}
      {@const jobs = jobsOf(c.id)}
      {@const doing = jobs.filter((j) => j.column === 'doing')}
      {@const desk = wsById(c.desk)}
      <button class="item" class:active={isCrew(c.id)} class:ring={st === 'waiting'} onclick={() => go({ k: 'crew', id: c.id, tab: 'chat' })}>
        <div class="line">
          <span class="face"><Avatar crew={c} size={30} /><span class="dot {st}"></span></span>
          <span class="name">{c.name}</span>
          <span class="chip">{c.preset}</span>
          <span class="grow"></span>
          {#if desk && desk.unread > 0}<span class="badge">{desk.unread}</span>{/if}
        </div>
        {#if summary(c.id)}<div class="sub summary">{summary(c.id)}</div>{/if}
        <!-- Pinned jobs, and a failed one until its chat is opened. -->
        {#each [...jobs.filter((j) => j.pinned && j.column === 'backlog'), ...jobs.filter((j) => (j.pinned || (j.failed && j.error_seen === false)) && (j.column === 'done' || j.column === 'review'))] as j (j.id)}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="sub pinned jobline" class:open={!!j.worker && isWs(j.worker)} class:error={!!problemOf(wsById(j.worker)) || j.failed} title={j.column === 'backlog' ? 'Pinned: open the board (right click: more)' : 'Pinned: open its chat (right click: more)'}
            oncontextmenu={(e) => openMenu(e, j, c.id)}
            onclick={(e) => { e.stopPropagation(); if (j.column === 'backlog') go({ k: 'crew', id: c.id, tab: 'board' }); else if (j.worker) go({ k: 'ws', id: j.worker }) }}
          >{j.pinned ? '📌' : '⚠'} {j.title} · {j.column === 'backlog' ? 'queued' : problemOf(wsById(j.worker)) || (j.failed ? 'did not finish' : j.column === 'review' ? 'to review' : 'done')}</div>
        {/each}
        {#each doing as j (j.id)}
          {@const w = wsById(j.worker)}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="sub jobline {problemOf(w) ? 'error' : (w?.status ?? '')}" class:open={!!j.worker && isWs(j.worker)} oncontextmenu={(e) => openMenu(e, j, c.id)}
            title="Open its chat (right click: more)"
            onclick={(e) => { e.stopPropagation(); if (j.worker) go({ k: 'ws', id: j.worker }); else go({ k: 'crew', id: c.id, tab: 'board' }) }}>{j.pinned ? '📌' : '↳'} {j.title}{problemOf(w) ? ' · ' + problemOf(w) : w?.activity ? ' · ' + w.activity : ''}</div>
        {:else}
          {#if desk?.status === 'working' || desk?.status === 'waiting'}
            <div class="sub {desk.status}">{desk.activity || statusLabel(desk)}</div>
          {:else if problemOf(desk)}
            <div class="sub error">{problemOf(desk)}</div>
          {:else if desk?.preview}
            <div class="preview">{desk.preview}</div>
          {/if}
        {/each}
      </button>
    {:else}
      <p class="none">Hire a crew member to hand out work.</p>
    {/each}
    {#if gone.length}
      <button class="ghost small gone" onclick={() => (showGone = !showGone)}>{showGone ? '▾' : '▸'} Let go ({gone.length})</button>
      {#if showGone}
        {#each gone as c (c.id)}
          <button class="item" class:active={isCrew(c.id)} onclick={() => go({ k: 'crew', id: c.id, tab: 'report' })}>
            <div class="line"><span class="face faded"><Avatar crew={c} size={26} /></span><span class="name muted">{c.name}</span><span class="chip">let go</span></div>
          </button>
        {/each}
      {/if}
    {/if}
    {#if crews.length}
      <button class="item small-item" class:active={active({ k: 'board' })} onclick={() => go({ k: 'board' })}>
        <div class="line"><span class="icon">▦</span> Team board</div>
      </button>
    {/if}
  {/snippet}
  {#snippet reviewsSection()}
    <div class="section">
      <span>Reviews</span>
      <span class="grow"></span>
      <!-- Auto review: Slack and Teams are checked for PRs you are asked to review. -->
      <button class="ghost small auto" class:on={s.settings?.review_inbox}
        title={s.settings?.review_inbox ? 'Auto review is on: awak looks in Slack and Teams for PRs you are asked to review and starts each here, answering in that thread. Click to turn it off.' : 'Auto review is off. Click to have awak look in Slack and Teams for PRs you are asked to review, and start each here.'}
        onclick={toggleAuto}><i></i>Auto</button>
      <button class="ghost small" onclick={() => (reviewUrl = reviewUrl === null ? '' : null)}>+ Review</button>
    </div>
    <div class="conns">
      <span class="conn {s.slackConnector === true ? 'c-ok' : s.slackConnector === false ? 'c-bad' : 'c-off'}"
        title={s.slackConnector === true ? 'The Slack connector is connected: agents read and post in Slack with it.' : s.slackConnector === false ? 'The Slack connector is not connected: connect Slack at claude.ai (Settings → Connectors) for your account.' : 'Slack connector: not seen yet (it shows once a chat starts).'}><i></i>Slack</span>
      <button class="conn {conn('Teams', 'Teams Activity').cls}" title={conn('Teams', 'Teams Activity').tip} onclick={testConnections}><i></i>Teams</button>
      <span class="grow"></span>
      <button class="conn" title="Reconnect Teams: a new Teams tab in Chrome (when Teams is stuck loading)" onclick={async () => { toast({ ws: null, title: 'Teams', body: 'Reconnecting: a new Teams tab in Chrome…' }); const r = await run(api('POST', '/api/browser/reset', {})); if (r !== undefined) toast({ ws: null, title: 'Teams', body: 'Reconnected: a new Teams tab, loaded.' }) }}>↻</button>
      <button class="conn" disabled={testing} onclick={testConnections}>{testing ? 'Testing…' : 'Test'}</button>
    </div>
    {#if testing && s.browserStep}<div class="signin" style="color: var(--green)"><span>{s.browserStep}</span></div>{/if}
    {#if reviewUrl !== null}
      <form class="reviewbox" onsubmit={startReview}>
        <!-- svelte-ignore a11y_autofocus -->
        <input bind:value={reviewUrl} placeholder="Pull request link" autocomplete="off" autofocus />
        <div class="reviewline">
          <input bind:value={reviewReply} placeholder="Slack/Teams link (optional)" autocomplete="off" />
          <button class="primary small">Review</button>
        </div>
      </form>
    {/if}
    {#snippet reviewItem(r: Review)}
      <!-- Its chat waiting on you (a permission, a question) rings, as a workspace does; at work, what it does. -->
      {@const w = wsById(r.workspace)}
      {@const asks = w?.status === 'waiting'}
      <div class="reviewrow">
        <button class="item" class:active={!!r.workspace && isWs(r.workspace)} class:ring={asks || needsOk(r)} onclick={() => openReview(r)}>
          <div class="line">
            <span class="rmark {asks ? 'asks' : r.state}">{REVIEW_STATE[r.state][0]}</span>
            <span class="name">{r.repo.split('/').pop()}#{r.number}</span>
            <span class="grow"></span>
            {#if w && w.unread > 0}<span class="badge">{w.unread}</span>{/if}
            <span class="rstate {r.paused ? 'closed' : asks || needsOk(r) ? 'asks' : r.state}">{r.paused ? 'paused' : asks && w ? statusLabel(w) : reviewLabel(r)}</span>
          </div>
          {#if r.title || r.author}<div class="preview">{r.title}{r.author ? ` · ${r.author}` : ''}</div>{/if}
          {#if r.hold}<div class="sub waiting">{r.hold}</div>{/if}
          {#if w && (w.status === 'working' || (w.status === 'waiting' && w.activity))}
            <div class="sub {w.status}">{w.activity || statusLabel(w)}</div>
          {:else if problemOf(w)}
            <div class="sub error">{problemOf(w)}</div>
          {/if}
        </button>
        {#if needsOk(r)}
          <button class="small primary" title="You looked: its chat approves it and posts the verdict" onclick={async () => { const w = await run(api<any>('POST', '/api/reviews/ok', { url: r.url })); if (w?.id) go({ k: 'ws', id: w.id }) }}>OK to approve</button>
          <button class="small ghost" title="Not approved: to History, nothing posted" onclick={() => run(api('POST', '/api/reviews/skip', { url: r.url }))}>Don't approve</button>
        {/if}
        {#if open(r)}
          {#if r.paused}
            <button class="ghost small x" title="Resume: watched again, and a review under way goes on" onclick={() => run(api('POST', '/api/reviews/resume', { url: r.url }))}>▶</button>
          {:else}
            <button class="ghost small x" title="Pause: its chat stops, and awak does not watch the PR until resumed" onclick={() => run(api('POST', '/api/reviews/pause', { url: r.url }))}>⏸</button>
          {/if}
          <button class="ghost small x" title="Stop: not wanted. Its chat stops, nothing more is done, and it goes to History" onclick={() => { if (confirm('Stop this review? Its chat stops and nothing more is done for it.')) run(api('POST', '/api/reviews/stop', { url: r.url })) }}>■</button>
        {/if}
        {#if !open(r)}
          <button class="ghost small x" title="Review again: back on the list, reviewed in its chat" onclick={async () => { const w = await run(api<any>('POST', '/api/reviews/again', { url: r.url })); if (w?.id) go({ k: 'ws', id: w.id }) }}>↻</button>
        {/if}
        <button class="ghost small x" title="Take off the list (its rounds still go in the log)" onclick={() => run(api('POST', '/api/reviews/dismiss', { url: r.url }))}>×</button>
      </div>
    {/snippet}
    {#each currentReviews as r (r.url)}
      {@render reviewItem(r)}
    {:else}
      {#if reviewUrl === null}<p class="none">+ Review a PR: approved once nothing blocks, checked again when the author pushes fixes.</p>{/if}
    {/each}
    {#if oldReviews.length}
      <button class="ghost small gone" onclick={() => (showOldReviews = !showOldReviews)}>{showOldReviews ? '▾' : '▸'} History ({oldReviews.length})</button>
      {#if showOldReviews}
        {#each oldReviews as r (r.url)}{@render reviewItem(r)}{/each}
      {/if}
    {/if}
  {/snippet}
  {#snippet repliesSection()}
    <!-- Auto replies to mentions: those waiting for you, and the page with them all. -->
    <button class="item small-item" class:active={active({ k: 'replies' })} onclick={() => go({ k: 'replies' })}>
      <div class="line" class:asks={toApprove > 0}>💬 Replies{toApprove ? ` · ${toApprove} to approve` : ''}</div>
    </button>
  {/snippet}
  {#snippet chatsSection()}
    {#each reviewChats as w (w.id)}
      {@const wl = watchStatus(w.id)}
      {@const looking = wl && (w.status === 'idle' || w.status === 'stopped')}
      <button class="item" class:active={isWs(w.id)} onclick={() => go({ k: 'ws', id: w.id })}>
        <div class="line"><span class="dot {looking ? 'look-' + wl[1] : w.status}" title={looking ? wl[0] : statusLabel(w)}></span>{#if isConcierge(w)}<img class="concierge" src="/api/avatar/concierge" alt="" /><span class="name">Concierge</span><span class="muted small">inbox</span>{:else}<span class="name">{w.name}</span>{/if}<span class="grow"></span>{#if w.unread > 0}<span class="badge">{w.unread}</span>{/if}</div>
        {#if w.preview}<div class="preview">{w.preview}</div>{/if}
      </button>
      {#if wl}<div class="watchline {wl[1]}"><span>{wl[1] === 'problem' ? '⚠ ' : ''}{wl[0]}</span><button class="ghost small" onclick={() => run(api('POST', `/api/workspaces/${w.id}/watch-now`, {}))}>Check now</button></div>{/if}
    {/each}

    {#each plain as w (w.id)}
      <button class="item" class:active={isWs(w.id)} class:ring={w.status === 'waiting'} onclick={() => go({ k: 'ws', id: w.id })}>
        <div class="line">
          <span class="dot {w.status}" title={statusLabel(w)}></span>
          {#if isConcierge(w)}<img class="concierge" src="/api/avatar/concierge" alt="" /><span class="name">Concierge</span><span class="muted small">inbox</span>{:else}<span class="name">{w.name}</span>{/if}
          {#if w.remote_control}<span class="rcmark" title={w.remote_url && w.status !== 'stopped' && w.status !== 'error' ? 'Remote Control connected' : 'Remote Control'}><i class:ok={!!w.remote_url && w.status !== 'stopped' && w.status !== 'error'}></i>📱</span>
          {:else if w.kind === 'terminal'}<span class="chip">tty</span>{/if}
          <span class="grow"></span>
          {#if w.unread > 0}<span class="badge">{w.unread}</span>{/if}
        </div>
        <div class="meta">
          {#if w.branch}<span class="branch">⎇ {w.branch}</span>{/if}
          <span class="path">{shortPath(w.cwd)}</span>
        </div>
        {#if w.status === 'waiting' || w.status === 'working'}
          <div class="sub {w.status}">{w.activity || statusLabel(w)}</div>
        {:else if w.problem}
          <div class="sub error">{w.problem}</div>
        {:else if w.preview}
          <div class="preview">{w.preview}</div>
        {/if}
      </button>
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
      {#if i === 0}<div class="phead">PLUGINS</div>{/if}
      {@const c = p.info?.contributes ?? {}}
      {#each c.pages ?? [] as pg (pg.id)}
        <button class="pl" class:on={s.view.k === 'plugin' && s.view.plugin === p.name && s.view.page === pg.id} onclick={() => go({ k: 'plugin', plugin: p.name, page: pg.id })}>{pg.icon || '▸'} {pg.title ?? pg.id}</button>
      {/each}
      {#if c.sidebar?.title}
        <div class="ptitle">{c.sidebar.title}</div>
        {#each p.sidebar as it}
          {#if it.url}
            <a class="pitem" href={it.url} target="_blank" rel="noopener noreferrer"><span style="color: {pluginColor(it.status ?? '')}">●</span> {it.title}{#if it.subtitle}<small>{it.subtitle}</small>{/if}</a>
          {:else}
            <button class="pitem" disabled={!c.pages?.[0]} onclick={() => c.pages?.[0] && go({ k: 'plugin', plugin: p.name, page: c.pages[0].id })}><span style="color: {pluginColor(it.status ?? '')}">●</span> {it.title}{#if it.subtitle}<small>{it.subtitle}</small>{/if}</button>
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
    {#if s.accounts.length > 1}
      <div class="usage" title="Plan used per account: the 5-hour window and the week">
        {#each s.accounts as a}
          {@const u = s.usages[a.id]?.five_hour}
          {@const wk = s.usages[a.id]?.seven_day}
          {@const tags = windowTags(a.id)}
          <div class="acct-usage">
            {#if !u && wk && a.agent === 'codex'}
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
        {/each}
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
    {#snippet forecast(id: string)}
      <!-- A window that runs out before it resets, at the current pace. -->
      {@const f = s.forecasts?.accounts.find((a) => a.id === id)?.windows.find(shortOfReset)}
      {#if f}<div class="forecast">⚠ {f.tag} {f.at ? `runs out ${whenAt(f.at)} at this pace` : 'at its cap'}</div>{/if}
    {/snippet}
    {#snippet dayBudget()}
      {#if s.forecasts?.day}<div class="forecast" class:calm={s.forecasts.day.outlook !== 'runs_out' && s.forecasts.day.outlook !== 'at_cap'}>Day budget · {s.forecasts.day.text}</div>{/if}
    {/snippet}
    <div class="links">
      <button class="ghost small" class:on={active({ k: 'schedules' })} onclick={() => go({ k: 'schedules' })}>⏱ Schedules</button>
      <!-- Knowledge holds Skills too: a skill waiting to be saved shows here and opens there. -->
      <button class="ghost small" class:on={active({ k: 'knowledge' }) || active({ k: 'skills' }) || active({ k: 'playbooks' })} class:due={s.skillDrafts.length > 0} onclick={() => go({ k: s.skillDrafts.length ? 'skills' : 'knowledge' })} title={s.skillDrafts.length ? `${s.skillDrafts.length} skill draft${s.skillDrafts.length === 1 ? '' : 's'} to save` : undefined}>⌕ Knowledge{s.skillDrafts.length ? ` · ${s.skillDrafts.length}` : ''}</button>
      <button class="ghost small" class:on={active({ k: 'usage' })} onclick={() => go({ k: 'usage' })}>◔ Usage</button>
      <button class="ghost small" class:on={active({ k: 'settings' })} onclick={() => go({ k: 'settings' })}>⚙ Settings</button>
    </div>
  </footer>
</aside>

<svelte:window onclick={() => (menu = null)} onkeydown={(e) => e.key === 'Escape' && (menu = null)} />
{#if menu}
  <div class="ctx" style:left="{menu.x}px" style:top="{menu.y}px" role="menu">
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
    box-shadow: 0 8px 24px #0008;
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
    font-size: 11.5px;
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
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
    padding: 12px 8px 4px;
  }
  .auto i { display: inline-block; width: 7px; height: 7px; border-radius: 50%; background: var(--muted); margin-right: 5px; vertical-align: 1px; }
  .auto.on i { background: var(--green, #4caf7a); }
  .asks { color: var(--orange, #e8a15c); }
  .signin { display: flex; align-items: center; gap: 6px; padding: 0 8px 4px; font-size: 11.5px; color: var(--orange, #e8a15c); }
  .signin span { flex: 1; }
  .conns { display: flex; align-items: center; gap: 2px; padding: 0 8px 4px; }
  .conns .grow { flex: 1; }
  .conns .conn { display: inline-flex; align-items: center; gap: 5px; width: auto; height: auto; min-height: 0; padding: 2px 8px; margin: 0; border: 0; border-radius: 6px; background: none; color: var(--fg); font-size: 12px; line-height: 1.4; }
  .conns .conn:hover { background: var(--panel2, rgba(255, 255, 255, 0.06)); }
  .conns .conn i { display: inline-block; flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
  .conns .conn.c-ok i { background: var(--green); }
  .conns .conn.c-bad i { background: var(--red, #e06c6c); }
  .conns .conn.c-wait i { background: var(--amber, #e8a15c); }
  .watchline { display: flex; align-items: center; gap: 6px; padding: 0 8px 4px 30px; font-size: 11.5px; }
  .watchline.checking { color: var(--green); }
  .watchline.waiting { color: var(--blue, #7fb5ff); }
  .watchline.problem { color: var(--red, #e06c6c); }
  .dot.look-checking { background: var(--green); }
  .dot.look-waiting { background: var(--blue, #7fb5ff); }
  .dot.look-problem { background: var(--red, #e06c6c); }
  .watchline span { flex: 1; }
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
  .item.active {
    background: var(--panel2);
    border-color: var(--border);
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
    color: #111;
    font-size: 11px;
    font-weight: 700;
    border-radius: 9px;
    padding: 0 6px;
    min-width: 18px;
    text-align: center;
  }
  .meta {
    display: flex;
    gap: 8px;
    font-size: 11.5px;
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
    font-size: 12.5px;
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
  .sub.pinned {
    cursor: pointer;
    color: var(--green, #6fcf8e);
  }
  .sub.pinned:hover {
    text-decoration: underline;
  }
  .sub.working {
    color: var(--blue);
  }
  .sub.waiting {
    color: var(--orange);
  }
  .sub.error {
    color: var(--red, #f07272);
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
    font-size: 11px;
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
    font-size: 12px;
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
    font-size: 12.5px;
    color: var(--fg);
    text-decoration: none;
    cursor: pointer;
  }
  .pitem small {
    color: var(--muted);
    font-size: 11.5px;
  }
  .links .due {
    color: var(--orange, var(--accent));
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
    font-size: 11px;
    color: var(--muted);
  }
  .acct-usage {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 11px;
    color: var(--muted);
    margin-bottom: 4px;
  }
  .acct-usage .line {
    display: flex;
    justify-content: space-between;
    gap: 6px;
  }
  .acct-usage .line.small {
    font-size: 10.5px;
  }
  .forecast {
    font-size: 10.5px;
    color: var(--orange, #f0a04b);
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
    background: var(--orange, #f0a04b);
  }
  .bar i.red {
    background: var(--red, #f07272);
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
  .reviewrow { display: flex; align-items: center; }
  .reviewrow .item { flex: 1; min-width: 0; }
  .reviewrow .x { opacity: 0.5; }
  .reviewrow:hover .x { opacity: 1; }
  .rmark.reviewing, .rstate.reviewing { color: var(--blue, #7fb5ff); }
  .rmark.waiting_fix, .rstate.waiting_fix, .rmark.waiting, .rstate.waiting { color: var(--orange, #f0a04b); }
  .rmark.approved, .rstate.approved { color: var(--green, #6fcf8e); }
  .rmark.asks, .rstate.asks { color: var(--orange, #f0a04b); }
  .rstate { font-size: 11.5px; color: var(--muted); white-space: nowrap; }
  .rcmark { font-size: 11px; display: inline-flex; align-items: center; gap: 3px; }
  .rcmark i { width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
  .rcmark i.ok { background: var(--green, #6fcf8e); }
  .sub.jobline {
    cursor: pointer;
    border-radius: 6px;
  }
  .sub.jobline:hover {
    background: var(--panel2);
  }
  /* A phone (or any touch screen): job rows big enough to tap. */
  @media (pointer: coarse), (max-width: 640px) {
    .sub.jobline {
      -webkit-line-clamp: 2;
      line-clamp: 2;
      min-height: 44px;
      margin: 4px 0 4px 2px;
      padding: 12px 12px;
      border: 1px solid var(--border);
      border-radius: 10px;
      background: var(--panel2);
      font-size: 15px;
      line-height: 1.3;
    }
    .sub.jobline.open {
      border-color: var(--accent);
    }
  }
  .navbtns { display: inline-flex; gap: 0; }
  .navbtns button { padding: 2px 7px; }
</style>
