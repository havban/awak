<script lang="ts">
  import { ago, api, crewById, usd, elapsed, go, loadEvents, recentSteps, run, s, shortPath, statusLabel, tokensLine, wsById, type Job } from './store.svelte'
  import { md } from './format'
  import Avatar from './Avatar.svelte'
  import Perm from './Perm.svelte'

  let { job, showCrew = '' }: { job: Job; showCrew?: string } = $props()
  let open = $state(false)
  let sendingBack = $state(false)
  let feedback = $state('')
  let busy = $state(false)

  const worker = $derived(wsById(job.worker))
  /** Finished (old files may still say "review"). */
  const finished = $derived(job.column === 'done' || job.column === 'review')
  const running = $derived(job.column === 'doing')
  const archived = $derived(!!crewById(job.crew)?.archived_at)
  const steps = $derived(running ? recentSteps(job.worker) : [])

  // A running job's steps come from its sub-agent's session.
  $effect(() => {
    if (running && job.worker && !s.events[job.worker]) loadEvents(job.worker).catch(() => {})
  })

  /** Tapping the card opens the sub-agent's chat; controls inside the card
   * (answering a question, sending back, stopping) keep working. */
  function onCard(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('button, a, input, textarea, select, label, .perm')) return
    if (worker) go({ k: 'ws', id: worker.id })
    else open = !open
  }

  async function sendBack() {
    if (!feedback.trim()) return
    busy = true
    const ok = await run(api('POST', `/api/jobs/${job.id}/send-back`, { feedback }))
    busy = false
    if (ok !== undefined) {
      feedback = ''
      sendingBack = false
    }
  }
  const tree = $derived(job.tree)
  /** Removes a finished job's worktree: asked first, and over uncommitted
   * changes asked again (they are discarded for good). */
  async function removeTree() {
    const t = job.tree
    if (!t) return
    if (!confirm(`Remove the worktree of “${job.title}”? The branch ${t.branch} stays${t.unpushed ? ', with its unpushed commits' : ''}.`)) return
    const lose = t.dirty === 1 ? 'It has 1 uncommitted change: removing the worktree discards it for good.' : `It has ${t.dirty} uncommitted changes: removing the worktree discards them for good.`
    if (t.dirty && !confirm(`${lose} Discard and remove?`)) return
    await run(api('POST', `/api/jobs/${job.id}/worktree/remove`, { force: t.dirty > 0 }))
  }

  // Its budget (its own, or its crew member's per job) and what its chats used.
  const limit = $derived(job.budget ?? crewById(job.crew)?.job_budget ?? null)
  const used = $derived(s.workspaces.filter((w) => w.job === job.id).reduce((n, w) => n + (w.api_usd ?? 0), 0))
  const step = (l: number) => {
    const x = Math.max(l * 0.5, 0.5)
    const p = Math.pow(10, Math.floor(Math.log10(x)) - 1)
    return Math.round(x / p) * p
  }
  const budgetAct = (act: string) => run(api('POST', `/api/jobs/${job.id}/budget`, { act }))

  async function remove() {
    const q = running ? `Stop the job “${job.title}”? Its sub-agent is stopped and the job is removed.` : `Remove the job “${job.title}”?`
    if (confirm(q)) await run(api('DELETE', `/api/jobs/${job.id}`))
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="job" class:failed={job.failed} class:running class:link={!!worker} onclick={onCard}>
  {#if running && worker}<div class="bar" class:paused={worker.status === 'waiting'}></div>{/if}
  <div class="top">
    <div class="title">
      <span class="t">{job.title}</span>
      <span class="meta">
        {#if showCrew}<span class="who"><Avatar crew={crewById(job.crew)} size={18} />{showCrew}</span>{/if}
        {#if job.failed}<span class="chip bad">failed</span>{/if}
        {#if job.feedback.length}<span class="chip">sent back ×{job.feedback.length}</span>{/if}
        {#if running && worker}
          <span class="live">running · {elapsed(job.started_at)}</span>
        {:else}
          <span class="muted">{ago(job.finished_at ?? job.started_at ?? job.created_at)}</span>
        {/if}
      </span>
      {#if running && worker}
        <span class="now {worker.status}">{worker.status === 'waiting' ? statusLabel(worker) : worker.activity || 'working…'}</span>
      {/if}
    </div>
    {#if worker}
      <button class="side" class:primary={worker.status === 'waiting'} onclick={() => go({ k: 'ws', id: worker.id })}
        aria-label={worker.status === 'waiting' ? 'Answer in the sub-agent' : 'Open the sub-agent'}>
        {worker.status === 'waiting' ? 'Answer' : 'Open'} ›
      </button>
    {/if}
  </div>

  <!-- What the sub-agent did last, newest at the bottom: it is moving.
       Always three lines while it runs, so the buttons below stay put. -->
  {#if tree}
    <div class="tree">
      <code class="branch" title={tree.removed ? '' : `${shortPath(tree.path)} · from ${tree.base}`}>⎇ {tree.branch}</code>
      {#if tree.removed}<span class="muted">worktree removed</span>
      {:else}
        {#if tree.dirty}<span class="dirty">● {tree.dirty} changed</span>{/if}
        {#if tree.ahead}<span class="muted">↑{tree.ahead} ahead</span>{/if}
        {#if tree.unpushed}<span class="muted">not pushed</span>{/if}
      {/if}
    </div>
    {#if tree.kept && !tree.removed && finished}
      <div class="kept">Worktree kept: {tree.kept}<span class="muted">{shortPath(tree.path)}</span></div>
    {/if}
  {/if}

  {#if running || steps.length}
    <ol class="steps" class:fixed={running}>
      {#each steps as st, i (i + st)}
        <li class:last={i === steps.length - 1}>{st.length > 140 ? st.slice(0, 140) + '…' : st}</li>
      {/each}
    </ol>
  {/if}

  <!-- A question or permission request from the sub-agent: answer it right
       here. The job stays in progress meanwhile. -->
  {#if running && worker && worker.pending.length}
    {#key worker.pending[0].request_id}
      <Perm ws={worker} req={worker.pending[0]} open={true} />
    {/key}
  {/if}

  {#if tokensLine(worker)}<div class="tok">{tokensLine(worker)}</div>{/if}
  {#if limit && (!finished || used > 0)}<div class="tok" class:over={used >= limit}>Budget: {usd(used)} of {usd(limit)}</div>{/if}
  {#if job.paused && !archived}
    <!-- Paused at a budget: waits in the backlog until raised, let go on once, or stopped. -->
    <div class="paused">
      <b>Paused: {job.paused.what} of {usd(job.paused.limit)} reached (used {usd(job.paused.used)})</b>
      <div class="row">
        <button class="small primary" onclick={() => budgetAct('raise')}>Raise by {usd(step(job.paused.limit))}</button>
        <button class="small" onclick={() => budgetAct('once')}>Continue once</button>
        <button class="small ghost" onclick={() => budgetAct('stop')}>Stop</button>
      </div>
    </div>
  {/if}
  {#if finished && job.result}
    <div class="preview">{job.result.length > 220 ? job.result.slice(0, 220) + '…' : job.result}</div>
  {/if}
  {#if open}
    <div class="body">
      {#if job.prompt && job.prompt !== job.title}<div class="prompt">{job.prompt}</div>{/if}
      {#if job.result}<div class="md result">{@html md(job.result)}</div>{/if}
      {#each job.feedback as f}<div class="fb">↩ {f}</div>{/each}
      {#each job.notes.filter((n) => !n.startsWith('Paused: ')) as n}<div class="note muted">{n}</div>{/each}
    </div>
  {/if}

  <div class="actions">
    {#if finished && !archived}
      {#if sendingBack}
        <textarea bind:value={feedback} rows="3" placeholder="What should change?"></textarea>
        <div class="row">
          <button class="small primary" disabled={busy || !feedback.trim()} onclick={sendBack}>Send back</button>
          <button class="small" onclick={() => (sendingBack = false)}>Cancel</button>
        </div>
      {:else}
        <button class="small" disabled={busy} onclick={() => (sendingBack = true)}>Not right? Send back…</button>
      {/if}
    {/if}
    {#if !archived}
      <button class="small ghost" onclick={() => { const t = prompt('New job title', job.title); if (t?.trim()) run(api('POST', `/api/jobs/${job.id}/rename`, { title: t })) }}>Rename</button>
    {/if}
    {#if worker?.remote_url}
      <a class="small rc" href={worker.remote_url} target="_blank" rel="noopener" title="This job's session in the Claude app / claude.ai/code">📱 Remote Control</a>
    {/if}
    {#if (finished || running) && worker?.kind === 'chat' && !archived}
      <button class="small ghost" title="Go on with this job's conversation in the Claude app (Remote Control)" onclick={() => run(api('POST', `/api/workspaces/${worker.id}/do/phone`))}>📱 Continue on phone</button>
    {/if}
    {#if !archived}
      <!-- Pinned jobs stay in the sidebar, queued, running or finished. -->
      <button class="small ghost" onclick={() => run(api('POST', `/api/jobs/${job.id}/pin`, { pinned: !job.pinned }))}>{job.pinned ? 'Unpin from sidebar' : '📌 Pin to sidebar'}</button>
    {/if}
    {#if finished && !archived && tree && !tree.removed}
      <button class="small ghost" onclick={removeTree}>Remove worktree…</button>
    {/if}
    <!-- Finished jobs stay: no Remove. Queued ones can be removed, running ones stopped. -->
    {#if !finished && !archived}
      <button class="small ghost danger" onclick={remove}>{running ? 'Stop' : 'Remove'}</button>
    {/if}
  </div>
</div>

<style>
  .paused {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12.5px;
    color: var(--orange);
  }
  .tok.over {
    color: var(--orange);
  }
  .job {
    position: relative;
    overflow: hidden;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .job.link {
    cursor: pointer;
  }
  .job.running {
    border-color: #3a5a8c;
  }
  .job.failed {
    border-color: #6b2b2b;
  }
  /* A moving bar along the top while the sub-agent works. */
  .bar {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 3px;
    background: linear-gradient(90deg, transparent, var(--blue), transparent);
    background-size: 40% 100%;
    background-repeat: no-repeat;
    animation: slide 1.4s linear infinite;
  }
  .bar.paused {
    background: var(--orange);
    animation: none;
    opacity: 0.8;
  }
  @keyframes slide {
    from {
      background-position: -40% 0;
    }
    to {
      background-position: 140% 0;
    }
  }
  .top {
    display: flex;
    gap: 8px;
    align-items: flex-start;
  }
  .title {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  /* Big enough to hit with a thumb, at the side of the card. */
  .side {
    flex: none;
    min-width: 76px;
    min-height: 44px;
    padding: 6px 12px;
    font-size: 14px;
    font-weight: 600;
  }
  .preview {
    font-size: 13px;
    color: var(--fg);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .t {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .meta {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
    align-items: center;
    font-size: 11.5px;
  }
  .live {
    color: var(--blue);
  }
  .who {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--muted);
  }
  .bad {
    color: var(--red);
    border-color: #6b2b2b;
  }
  .now {
    font-size: 12px;
    color: var(--blue);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .now.waiting {
    color: var(--orange);
  }
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-family: var(--mono);
    font-size: 11.5px;
    color: var(--muted);
  }
  /* One line per step, so the newest is easy to spot. */
  .steps.fixed {
    height: calc(3 * 1.45em + 4px);
    overflow: hidden;
  }
  .steps li {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .steps li::before {
    content: '· ';
  }
  .steps li.last {
    color: var(--fg);
  }
  .steps li.last::before {
    content: '› ';
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
  }
  .prompt {
    white-space: pre-wrap;
    color: var(--muted);
    max-height: 200px;
    overflow: auto;
  }
  .result {
    border-top: 1px solid var(--border);
    padding-top: 6px;
    max-height: 420px;
    overflow: auto;
  }
  .fb {
    color: var(--purple);
    white-space: pre-wrap;
  }
  .note {
    font-size: 12px;
  }
  .tree {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
    font-size: 11.5px;
    min-width: 0;
  }
  .branch {
    color: var(--purple);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }
  .dirty {
    color: var(--orange);
  }
  .kept {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 12px;
    color: var(--orange);
    border: 1px solid var(--orange);
    border-radius: 6px;
    padding: 5px 8px;
    overflow-wrap: anywhere;
  }
  .tok {
    font-size: 11.5px;
    color: var(--muted);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .actions:empty {
    display: none;
  }
  textarea {
    width: 100%;
  }
  .rc {
    font-size: 12.5px;
    text-decoration: none;
    padding: 3px 8px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
</style>
