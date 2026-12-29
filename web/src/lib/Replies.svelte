<script lang="ts">
  import { api, go, run, s, wsById, type Reply } from './store.svelte'
  import TopBar from './TopBar.svelte'

  // Auto replies to mentions in Slack and Teams: the switch, the ones
  // waiting for approval (editable), and what was sent.
  const waiting = $derived(s.replies.filter((r) => r.state === 'pending' || r.state === 'failed').slice().reverse())
  const done = $derived(s.replies.filter((r) => r.state === 'sent' || r.state === 'sending').slice().reverse().slice(0, 200))
  // Discarded: kept to look back at, and restorable (folded away).
  const gone = $derived(s.replies.filter((r) => r.state === 'discarded').slice().reverse().slice(0, 200))
  let showGone = $state(false)
  const restore = (r: Reply) => run(api('POST', `/api/replies/${r.id}/restore`, {}), "Couldn't restore the reply")
  const on = $derived(!!s.settings?.auto_reply)
  // Everything agents posted in Slack and Teams (posts.rs), newest first.
  let postsOf = $state('')
  const posts = $derived(s.posts.filter((p) => !postsOf || p.app === postsOf).slice().reverse().slice(0, 200))
  let edits = $state<Record<string, string>>({})
  let crewOf = $state<Record<string, string>>({})
  let alts = $state<Record<string, string>>({})
  // Existing jobs and chats a job request can go to (related first).
  let targets = $state<Record<string, { workspace: string; label: string; related: boolean }[]>>({})
  let targetOf = $state<Record<string, string>>({})
  $effect(() => {
    for (const r of waiting) {
      if (r.job && !r.job.id && !targets[r.id]) {
        targets[r.id] = []
        api<any[]>('POST', `/api/replies/${r.id}/targets`, {}).then((t) => {
          targets[r.id] = t ?? []
          const rel = (t ?? []).find((x) => x.related)
          if (rel && !targetOf[r.id]) targetOf[r.id] = rel.workspace
        }).catch(() => {})
      }
    }
  })
  async function sendTo(r: Reply) {
    const workspace = targetOf[r.id]
    if (!workspace) return
    await run(api('POST', `/api/replies/${r.id}/send-to`, { workspace }), "Couldn't send it there")
  }
  async function answer(r: Reply) {
    const text = (alts[r.id] ?? '').trim()
    if (!text) return
    const ok = await run(api('POST', `/api/replies/${r.id}/answer`, { text }), "Couldn't send your answer")
    if (ok !== undefined) delete alts[r.id]
  }
  const crews = $derived(s.crews.filter((c) => !c.archived_at))
  async function setAnswers(on: boolean) {
    if (!s.settings) return
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, auto_send_answers: on }))
    if (r !== undefined) s.settings = { ...s.settings, auto_send_answers: on }
  }
  async function askFirst(app: string, on: boolean) {
    if (!s.settings) return
    const reply_ask_first = [...(s.settings.reply_ask_first ?? []).filter((a) => a !== app), ...(on ? [app] : [])]
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, reply_ask_first }))
    if (r !== undefined) s.settings = { ...s.settings, reply_ask_first }
  }
  const posted = (r: Reply) => run(api('POST', `/api/replies/${r.id}/posted`, {}), "Couldn't mark the reply as posted")
  async function makeJob(r: Reply) {
    const crew = crewOf[r.id] ?? crews[0]?.name
    if (!crew) return
    await run(api('POST', `/api/replies/${r.id}/job`, { crew, title: edits[r.id] ?? null }), "Couldn't create the job")
    delete edits[r.id]
  }

  const when = (t: string) => new Date(t).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })
  // As replies.rs (Reply::title, where_line, by_line): who wrote what it
  // answers, or for a new post of its own, where it goes; and which chat
  // drafted it.
  const newPost = (r: Reply) => !r.from && !r.message
  const inThread = (l: string) => l.includes('teams.microsoft.com/l/message/') || (l.includes('.slack.com/archives/') && l.split(/[/?]/).some((p) => /^p\d/.test(p)))
  function title(r: Reply) {
    const app = r.app === 'slack' ? 'Slack' : r.app === 'teams' ? 'Teams' : ''
    const thread = inThread(r.link)
    if (r.from) return r.from
    if (r.message) return 'A message'
    if (r.place) return `New post in ${r.place}${thread ? ' (thread)' : ''}`
    if (thread && app) return `New post (${app} thread)`
    return app ? `New post (${app})` : 'New post'
  }
  const place = (r: Reply) => [r.app, newPost(r) ? '' : r.place, r.kind === 'dm' ? 'direct message' : ''].filter(Boolean).join(' · ')
  function byLine(r: Reply) {
    const b = r.by
    if (!b) return ''
    if (b.crew && b.job) return `from ${b.crew}'s job: ${b.job}`
    return b.crew ? `from ${b.crew} (${b.chat})` : `from the chat ${b.chat}`
  }
  // The draft box: as tall as its text (long lines wrapped), 3 to 12 lines.
  const rows = (t: string) => Math.min(12, Math.max(3, t.split('\n').reduce((n, l) => n + Math.max(1, Math.ceil(l.length / 80)), 0)))

  async function toggle() {
    if (!s.settings) return
    const next = !s.settings.auto_reply
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, auto_reply: next }))
    if (r !== undefined) s.settings = { ...s.settings, auto_reply: next }
  }
  async function send(r: Reply) {
    await run(api('POST', `/api/replies/${r.id}/send`, { text: edits[r.id] ?? null }), "Couldn't send the reply")
    delete edits[r.id]
  }
  const discard = (r: Reply) => run(api('POST', `/api/replies/${r.id}/discard`, {}), "Couldn't discard the reply")
</script>

<TopBar title="Replies" />
<div class="page">
<div class="page-body">
  <div class="row">
    <p class="muted grow">Every {Math.max(5, s.settings?.review_inbox_minutes ?? 5)} minutes awak looks in Slack and Teams for messages that mention you. A direct message, or a thread you wrote in before, is answered right away, unless you ask to see it first; others wait here for you. Each reply says Claude posted it.</p>
    <button class="switch" class:on aria-pressed={on} onclick={toggle}><i></i>{on ? 'Auto reply on' : 'Auto reply off'}</button>
  </div>
  <label class="check"><input type="checkbox" checked={!!s.settings?.auto_send_answers} onchange={(e) => setAnswers((e.target as HTMLInputElement).checked)} /> <span>Send answers without asking, in channels too</span></label>
  <div class="check">Always ask me first in
    {#each [['slack', 'Slack'], ['teams', 'Teams']] as [k, label] (k)}<label class="check"><input type="checkbox" checked={!!s.settings?.reply_ask_first?.includes(k)} onchange={(e) => askFirst(k, (e.target as HTMLInputElement).checked)} /> <span>{label}</span></label>{/each}
  </div>
  <label class="check">Requests for work become jobs for
    <select aria-label="Requests for work become jobs for" value={s.settings?.auto_job_crew ?? ''} onchange={async (e) => { if (!s.settings) return; const v = (e.target as HTMLSelectElement).value; const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, auto_job_crew: v })); if (r !== undefined) s.settings = { ...s.settings, auto_job_crew: v } }}>
      <option value="">Ask me</option>
      {#each crews as c}<option value={c.name}>{c.name}</option>{/each}
    </select>
  </label>

  <h3>Waiting for you ({waiting.length})</h3>
  {#each waiting as r (r.id)}
    <div class="card asks">
      <div class="head"><b>{title(r)}</b><span class="muted">{place(r)}</span><span class="grow"></span><span class="muted">{when(r.at)}</span><a href={r.posted_link ?? r.link} target="_blank" rel="noreferrer">Open</a></div>
      {#if byLine(r)}<div class="by">{byLine(r)}</div>{/if}
      {#if r.message}<div class="msg">“{r.message}”</div>{/if}
      {#if r.error}<div class="err">{r.unconfirmed ? 'Not confirmed' : 'Not sent'}: {r.error}</div>{/if}
      {#if r.job && !r.job.id}
        <div class="jobtag">Job request</div>
        <input value={edits[r.id] ?? r.job.title} oninput={(e) => (edits[r.id] = (e.target as HTMLInputElement).value)} placeholder="job title" aria-label="Job title" />
        <div class="msg">{r.job.prompt}</div>
        <div class="msg">{r.acked ? "Posted in the thread already" : "Then posted in the thread"}: {r.text}</div>
        <!-- Or no job: the user's own answer, posted instead. -->
        <div class="row"><input class="grow" value={alts[r.id] ?? ''} oninput={(e) => (alts[r.id] = (e.target as HTMLInputElement).value)} placeholder="Or answer it yourself instead (no job)…" aria-label="Or answer it yourself instead (no job)" /><button class="small" disabled={!(alts[r.id] ?? '').trim()} onclick={() => answer(r)}>Send my answer</button></div>
        {#if targets[r.id]?.length}
          <div class="row"><span class="muted">Or send to existing work</span>
            <select aria-label="Send to existing work" value={targetOf[r.id] ?? ''} onchange={(e) => (targetOf[r.id] = (e.target as HTMLSelectElement).value)}>
              <option value="" disabled>a job or chat</option>
              {#each targets[r.id] as t (t.workspace)}<option value={t.workspace}>{t.related ? `★ ${t.label} (same PR, ticket or thread)` : t.label}</option>{/each}
            </select>
            <button class="small" disabled={!targetOf[r.id]} onclick={() => sendTo(r)}>Send to it</button>
          </div>
        {/if}
        <div class="row">
          <select aria-label="Crew member for the job" value={crewOf[r.id] ?? crews[0]?.name ?? ''} onchange={(e) => (crewOf[r.id] = (e.target as HTMLSelectElement).value)}>
            {#each crews as c}<option value={c.name}>{c.name}</option>{/each}
          </select>
          <button class="primary small" disabled={!crews.length} onclick={() => makeJob(r)}>Create job</button><button class="small" onclick={() => discard(r)}>Discard</button>
        </div>
      {:else}
        <textarea aria-label={`Reply to ${title(r)}`} rows={rows(edits[r.id] ?? r.text)} value={edits[r.id] ?? r.text} oninput={(e) => (edits[r.id] = (e.target as HTMLTextAreaElement).value)}></textarea>
        <div class="row"><button class="primary small" onclick={() => send(r)}>{r.unconfirmed ? 'Send again' : 'Send reply'}</button>{#if r.unconfirmed}<button class="small" onclick={() => posted(r)}>It is posted</button>{/if}<button class="small" onclick={() => discard(r)}>Discard</button></div>
      {/if}
    </div>
  {:else}
    <p class="muted">Nothing to approve.</p>
  {/each}

  {#if gone.length}
    <div class="row"><h3>Discarded ({gone.length})</h3><button class="small ghost" aria-expanded={showGone} onclick={() => (showGone = !showGone)}>{showGone ? 'Hide' : 'Show'}</button></div>
    {#if showGone}
      {#each gone as r (r.id)}
        <div class="card">
          <div class="head"><b>{title(r)}</b><span class="muted">{place(r)}</span><span class="grow"></span><span class="muted">{when(r.at)}</span><a href={r.posted_link ?? r.link} target="_blank" rel="noreferrer">Open</a></div>
      {#if byLine(r)}<div class="by">{byLine(r)}</div>{/if}
          {#if r.message}<div class="msg">“{r.message}”</div>{/if}
          {#if r.job}<div class="jobtag">Job request: {r.job.title}</div><div class="msg">{r.job.prompt}</div>{/if}
          <div class="text">{r.text}</div>
          <div class="row"><span class="muted">{r.discarded_at ? `discarded ${when(r.discarded_at)}` : 'discarded'}</span><span class="grow"></span><button class="small" onclick={() => restore(r)}>Restore</button></div>
        </div>
      {/each}
    {/if}
  {/if}

  <div class="row"><h3>Posted in Slack and Teams ({posts.length})</h3><span class="grow"></span>
    {#each [['', 'All'], ['slack', 'Slack'], ['teams', 'Teams']] as [k, label] (k)}<button class="small seg" aria-pressed={postsOf === k} onclick={() => (postsOf = k)}>{label}</button>{/each}
  </div>
  {#each posts as p (p.id + p.at)}
    <div class="card post">
      <div class="head"><b>{p.app === 'slack' ? 'Slack' : 'Teams'}</b><span class="muted">{p.place}</span><span class="grow"></span><span class="muted">{when(p.at)}</span>
        {#if p.link}<a href={p.link} target="_blank" rel="noreferrer">Open</a>{/if}
        {#if wsById(p.workspace)}<button class="small ghost" onclick={() => go({ k: 'ws', id: p.workspace })}>Chat{p.chat ? `: ${p.chat}` : ''}</button>{/if}
      </div>
      <div class="text">{p.text}</div>
      <div class="state" class:ok={p.state === 'posted'} class:bad={p.state === 'failed'}>{p.state === 'posted' ? 'posted' : p.state === 'failed' ? 'not posted' : 'posting…'}</div>
      {#if p.error}<div class="state bad">{p.error}</div>{/if}
    </div>
  {:else}
    <p class="muted">Nothing posted yet. Every post an agent makes in Slack or Teams shows here.</p>
  {/each}

  <h3>Auto replies sent ({done.length})</h3>
  {#each done as r (r.id)}
    <div class="card">
      <div class="head"><b>{title(r)}</b><span class="muted">{place(r)}</span><span class="grow"></span><span class="muted">{when(r.at)}</span><a href={r.posted_link ?? r.link} target="_blank" rel="noreferrer">Open</a></div>
      {#if byLine(r)}<div class="by">{byLine(r)}</div>{/if}
      {#if r.message}<div class="msg">“{r.message}”</div>{/if}
      <div class="text">{r.text}</div>
      <div class="state" class:ok={r.state === 'sent'}>{r.sent_to ? `sent to ${r.sent_to}` : r.job?.crew ? `job for ${r.job.crew}: ${r.job.title}` : r.state === 'sending' ? 'sending…' : r.auto ? 'sent by itself' : 'sent, approved'}</div>
    </div>
  {:else}
    <p class="muted">Nothing sent yet.</p>
  {/each}
</div>
</div>

<style>
  h3 { margin: 8px 0 0; }
  .row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .grow { flex: 1; }
  .card { border: 1px solid var(--border); border-radius: 8px; padding: 10px 12px; background: var(--panel); display: flex; flex-direction: column; gap: 6px; }
  .card.asks { border-color: var(--orange); }
  .state.bad { color: var(--red); }
  .head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .msg { color: var(--muted); font-size: 13px; }
  .text { white-space: pre-wrap; }
  .state { font-size: var(--fs-xs); color: var(--muted); }
  .state.ok { color: var(--green); }
  .jobtag { font-size: var(--fs-xs); font-weight: 700; color: var(--accent); }
  .check { display: flex; gap: 8px; align-items: center; font-size: 13px; }
  .err { color: var(--red); font-size: 13px; }
  textarea { width: 100%; box-sizing: border-box; resize: vertical; }
  .by { color: var(--muted); font-size: var(--fs-sm); margin-top: -4px; }
</style>
