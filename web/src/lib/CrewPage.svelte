<script lang="ts">
  import EffortSelect from './EffortSelect.svelte'
  import { accountName, ago, budgetInput, confirmAsk, parseBudget, usd, api, toast, crewById, crewStatus, DONE_RANGES, deskOf, elapsed, go, inDoneRange, jobsOf, loadEvents, pronouns, recentSteps, run, s, setDoneRange, shortPath, statusLabel, tokensLine, kTokens, wsById, type Crew, type CrewTab, type DoneRange, type Job, type Ws } from './store.svelte'
  import { md } from './format'
  import { attachable } from './attach'
  import AccountSelect from './AccountSelect.svelte'
  import TopBar from './TopBar.svelte'
  import Chat from './Chat.svelte'
  import Board from './Board.svelte'
  import Avatar from './Avatar.svelte'
  import Suggestions from './Suggestions.svelte'
  import { Completer } from './completer.svelte'

  let { crew, tab }: { crew: Crew; tab: CrewTab } = $props()

  const desk = $derived(deskOf(crew))
  const archived = $derived(!!crew.archived_at)
  const status = $derived(crewStatus(crew))

  let title = $state('')
  let jobAccount = $state('')
  let details = $state('')
  /** New jobs start pinned to the sidebar: the last choice, kept in this browser. */
  let pinNew = $state((() => { try { return localStorage.getItem('awak.pinNewJobs') === '1' } catch { return false } })())
  $effect(() => { try { localStorage.setItem('awak.pinNewJobs', pinNew ? '1' : '0') } catch { /* private mode */ } })
  /** The job finds or creates its Jira ticket: from Settings until changed here. */
  let jiraOn = $state(false)
  let jiraProject = $state('')
  let jiraTouched = false
  /** Its own branch and worktree: the crew member's choice until changed here. */
  let treeChoice = $state<boolean | null>(null)
  const treeDefault = $derived(crew.worktree ?? s.settings?.job_worktrees ?? true)
  $effect(() => {
    const st = s.settings
    if (st && !jiraTouched) {
      jiraOn = st.jira_for_jobs
      jiraProject = st.jira_project
    }
  })
  /** The project typed here becomes the default (Settings). */
  async function setJiraDefault() {
    if (!s.settings) return
    const key = jiraProject.trim().toUpperCase()
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, jira_project: key }), "Couldn't set the Jira project")
    if (r) {
      s.settings = { ...s.settings, jira_project: key }
      toast({ ws: null, title: 'Default Jira project set', body: `${key} is the default Jira project now` })
    }
  }
  // `/` and `@` completion in the job's title and instructions, from the crew member's folder.
  let titleBox = $state<HTMLInputElement>()
  let detailsBox = $state<HTMLTextAreaElement>()
  const titleC = new Completer(() => `/api/crew/${crew.id}/complete`, () => title, (t) => (title = t))
  const detailsC = new Completer(() => `/api/crew/${crew.id}/complete`, () => details, (t) => (details = t))

  /** The new job's dialog, for instructions longer than a title. */
  let dlg = $state<HTMLDialogElement>()
  const lines = $derived(details.trim() ? details.trim().split('\n').length : 0)
  let memory = $state<string | null>(null)
  let handTo = $state('')
  let letting = $state(false)

  /** Changing the character in words: what was asked, and Claude's proposal. */
  type Character = { preset: string; traits: Record<string, number>; brief: string; why: string }
  let charAsk = $state('')
  let charBusy = $state(false)
  let proposal = $state<Character | null>(null)
  async function suggestCharacter(e: Event) {
    e.preventDefault()
    if (!charAsk.trim() || charBusy) return
    charBusy = true
    proposal = (await run(api<Character>('POST', `/api/crew/${crew.id}/character/suggest`, { ask: charAsk }), "Couldn't suggest a change")) ?? null
    charBusy = false
  }
  async function applyCharacter() {
    if (!proposal) return
    if ((await run(api('POST', `/api/crew/${crew.id}/character`, proposal), "Couldn't apply the change")) !== undefined) {
      proposal = null
      charAsk = ''
    }
  }

  // Tabs that scroll sideways (a phone) fade on the right while more is there.
  let tabsEl = $state<HTMLElement>()
  let tabsMore = $state(false)
  function checkTabs() {
    if (tabsEl) tabsMore = tabsEl.scrollLeft + tabsEl.clientWidth < tabsEl.scrollWidth - 2
  }
  $effect(() => {
    if (!tabsEl) return
    checkTabs()
    const ro = new ResizeObserver(checkTabs)
    ro.observe(tabsEl)
    return () => ro.disconnect()
  })

  function setTab(t: typeof tab) {
    go({ k: 'crew', id: crew.id, tab: t }, 'replace')
  }

  // Memory tab: this crew member's file, or another's (read-only to them).
  // svelte-ignore state_referenced_locally (the page is rebuilt per crew member)
  let memWho = $state(crew.id)
  $effect(() => {
    if (tab !== 'memory') return
    const who = memWho
    memory = null
    api('POST', `/api/crew/${who}/memory`).then((r) => (memory = r.text)).catch(() => (memory = ''))
  })

  // Working now: each running sub-agent, with the latest bit of its session.
  const running = $derived(jobsOf(crew.id).filter((j) => j.column === 'doing'))
  $effect(() => {
    for (const j of running) if (j.worker && !s.events[j.worker]) loadEvents(j.worker).catch(() => {})
  })

  // Report tab.
  const all = $derived(jobsOf(crew.id))
  const count = (c: string) => all.filter((j) => j.column === c).length
  const inCol = (c: string): Job[] => all.filter((j) => j.column === c)
  const doneJobs = $derived(
    all.filter((j) => (j.column === 'done' || j.column === 'review') && inDoneRange(j.finished_at)).sort((a, b) => (b.finished_at ?? '').localeCompare(a.finished_at ?? '')),
  )
  // Everything this crew member used: their chat and every job.
  const usage = $derived.by(() => {
    const mine = s.workspaces.filter((w) => w.id === crew.desk || (w.crew === crew.id && w.job))
    const sum = (k: 'tokens_in' | 'tokens_out' | 'tokens_cached') => mine.reduce((n, w) => n + (w[k] ?? 0), 0)
    return { tin: sum('tokens_in'), tout: sum('tokens_out'), cached: sum('tokens_cached'), usd: mine.reduce((n, w) => n + (w.api_usd ?? 0), 0) }
  })

  // The next job's budget, as typed ("$5", "2M"); empty: the per-job budget.
  let jobBudget = $state('')
  let jobEffort = $state('')
  // About tab: budgets per job and per day, as typed.
  // svelte-ignore state_referenced_locally (the page is rebuilt per crew member)
  let budgetJob = $state(budgetInput(crew.job_budget))
  // svelte-ignore state_referenced_locally
  let budgetDay = $state(budgetInput(crew.day_budget))
  const rate = $derived(s.forecasts?.rate ?? 0.7e-6)
  const said = (t: string) => {
    const b = parseBudget(t, rate)
    return b instanceof Error ? 'say $5, or 2M tokens' : b == null ? 'none' : usd(b)
  }
  async function saveBudgets() {
    const c = await run(api('POST', `/api/crew/${crew.id}/budget`, { job: budgetJob, day: budgetDay }), "Couldn't save the budget")
    if (c) {
      budgetJob = budgetInput(c.job_budget)
      budgetDay = budgetInput(c.day_budget)
    }
  }
  // About tab: where they work.
  // svelte-ignore state_referenced_locally (the page is rebuilt per crew member)
  let folder = $state(crew.cwd)
  async function saveFolder() {
    const c = await run(api('POST', `/api/crew/${crew.id}/folder`, { cwd: folder }), "Couldn't change the folder")
    if (c) folder = c.cwd
  }

  async function askReport() {
    if (!desk) return
    const prompt =
      'Write a short report of your work: what is done, what is in progress, and what is next. Include the results of finished jobs. Use `awak job list` for your board.'
    if ((await run(api('POST', `/api/workspaces/${desk.id}/send`, { text: prompt }), "Couldn't ask for a report")) !== undefined) setTab('chat')
  }

  async function addJob(e: Event) {
    e.preventDefault()
    if (!title.trim()) return
    if (jiraOn && !jiraProject.trim()) return alert("Name the Jira project for the job's ticket (its key, e.g. PROJ)")
    const jira = jiraOn ? jiraProject.trim().toUpperCase() : ''
    const j = await run(api('POST', `/api/crew/${crew.id}/jobs`, { title, prompt: details, account: jobAccount || null, pinned: pinNew, jira, budget: jobBudget, effort: jobEffort, worktree: treeChoice }), "Couldn't add the job")
    if (j) {
      title = ''
      details = ''
      jobBudget = ''
      jobEffort = ''
      treeChoice = null
      dlg?.close()
    }
  }

  async function letGo() {
    const others = s.crews.filter((c) => !c.archived_at && c.id !== crew.id)
    const to = others.find((c) => c.id === handTo)
    const what = to ? `Their unfinished jobs go to ${to.name}.` : 'Their unfinished jobs are stopped.'
    if (!(await confirmAsk({ title: `Let ${crew.name} go?`, body: `${what} Their past jobs, chats and memory are kept, read-only.`, confirm: `Let ${crew.name} go`, cancel: 'Keep', danger: true }))) return
    if ((await run(api('POST', `/api/crew/${crew.id}/let-go`, { to: handTo || null }), `Couldn't let ${crew.name} go`)) !== undefined) letting = false
  }

  async function interrupt() {
    if (desk) await run(api('POST', `/api/workspaces/${desk.id}/do/interrupt`), "Couldn't stop it")
  }
  async function newChat() {
    if (desk && (await confirmAsk({ title: `Start a new conversation with ${crew.name}?`, body: 'They forget this one. Their memory file stays.', confirm: 'Start new', cancel: 'Keep' })))
      await run(api('POST', `/api/workspaces/${desk.id}/do/clear`), "Couldn't start a new conversation")
  }
  /** A job's chat between turns: what it waits for, not "working…". */
  function jobState(w: Ws): string {
    if (w.status === 'idle' || w.status === 'stopped') {
      if (w.watching) return `watching · ${w.watching}`
      if (w.activity) return w.activity
      return w.status === 'stopped' ? 'paused: goes on with the next message' : 'idle'
    }
    return w.activity || 'working…'
  }
</script>

<TopBar
  title={crew.name}
  sub={`${pronouns(crew)} · ${crew.preset} · ${shortPath(crew.cwd)}${archived ? ' · let go' : desk ? ' · ' + statusLabel({ ...desk, status }) : ''}`}
>
  {#if desk && (desk.status === 'working' || desk.status === 'waiting')}
    <button class="danger small" title="Interrupt: stop the current turn" onclick={interrupt}>Stop</button>
  {/if}
</TopBar>
<div class="tabwrap" class:more={tabsMore}>
<nav class="tabs" aria-label={`${crew.name}'s pages`} bind:this={tabsEl} onscroll={checkTabs}>
  <span class="me"><Avatar {crew} size={34} /></span>
  {#each [['chat', 'Chat'], ['board', 'Board'], ['report', 'Report'], ['memory', 'Memory'], ['about', 'About']] as [k, l] (k)}
    <button class="seg" aria-current={tab === k ? 'page' : undefined} onclick={() => setTab(k as CrewTab)}>{l}</button>
  {/each}
</nav>
</div>

{#if running.length && tab !== 'chat'}
  <div class="now">
    <h2 class="label eyebrow">Working now · {running.length}/{s.settings?.crew_max_subagents ?? 3} jobs</h2>
    <div class="cards">
      {#each running as j (j.id)}
        {@const w = wsById(j.worker)}
        {@const steps = recentSteps(j.worker)}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div class="nowcard" class:waiting={w?.status === 'waiting'} onclick={(e) => { if (w && !(e.target as HTMLElement).closest('button')) go({ k: 'ws', id: w.id }) }}>
          {#if w}<div class="bar" class:paused={w.status === 'waiting'}></div>{/if}
          <!-- One line each and three step lines always: every card the same height. -->
          <b class="one">{j.title}</b>
          <span class="live">running · {elapsed(j.started_at)}</span>
          <span class="act one {w?.status ?? ''}" title={w?.pending[0]?.input?.questions?.[0]?.question ?? ''}>{w ? (w.status === 'waiting' ? (w.pending[0]?.tool_name === 'AskUserQuestion' ? `has a question: ${w.pending[0].input?.questions?.[0]?.question ?? ''}` : statusLabel(w)) : jobState(w)) : 'starting…'}</span>
          <div class="nowsteps">
            {#each steps as st, i (i + st)}
              <code class:last={i === steps.length - 1}>{i === steps.length - 1 ? '› ' : '· '}{st.length > 120 ? st.slice(0, 120) + '…' : st}</code>
            {/each}
          </div>
          {#if w}
            <button class="small" class:primary={w.status === 'waiting'} onclick={() => go({ k: 'ws', id: w.id })}>{w.status === 'waiting' ? 'Answer' : 'Open chat'}</button>
          {/if}
        </div>
      {/each}
    </div>
  </div>
{/if}

{#if tab === 'chat'}
  {#if desk}
    {#key desk.id}<Chat ws={desk} header={false} readonly={archived} />{/key}
  {:else}
    <p class="muted pad">This crew member's chat was deleted. Start a new conversation from About.</p>
  {/if}
{:else if tab === 'board'}
  <div class="page">
    <div class="page-body wide">
      {#if !archived}
        <form class="card add" onsubmit={addJob}>
          <div class="addrow">
            <input bind:value={title} bind:this={titleBox} placeholder={`New job for ${crew.name} (/ for skills, @ for files)`} aria-label={`New job for ${crew.name}`} autocomplete="off"
              oninput={() => titleC.refresh(titleBox)} onkeydown={(e) => titleC.key(e, titleBox)} onblur={() => setTimeout(() => (titleC.sugg = []), 150)} />
            <button type="button" class="small" title="Write the instructions in a larger box" onclick={() => dlg?.showModal()}>✎ {lines ? `Instructions · ${lines} line${lines === 1 ? '' : 's'}` : 'Instructions…'}</button>
            <button class="primary small" disabled={!title.trim()}>Add to backlog</button>
          </div>
          <Suggestions c={titleC} onpick={(i) => titleC.pick(i, titleBox)} />
          {#if title.trim()}
            <div class="addrow">
              <AccountSelect bind:value={jobAccount} inherit label="Runs on" inheritLabel={`${crew.name}'s account (${accountName(crew.account)})`} />
              <label class="check"><input type="checkbox" bind:checked={pinNew} /> 📌 Pin to sidebar</label>
              <label class="check"><input type="checkbox" bind:checked={jiraOn} onchange={() => (jiraTouched = true)} /> 🎫 Jira ticket</label>
              {#if jiraOn}<input class="jirakey" bind:value={jiraProject} oninput={() => (jiraTouched = true)} placeholder="Project key" autocomplete="off" />
                {#if jiraProject.trim() && jiraProject.trim().toUpperCase() !== (s.settings?.jira_project ?? '')}<button type="button" class="ghost small" onclick={setJiraDefault}>Set as default</button>{/if}{/if}
              <label class="check" title="How hard Claude thinks on this job. Higher uses more of the plan.">Effort <EffortSelect bind:value={jobEffort} /></label>
              <label class="check budgetbox" title="At API prices: $5, or tokens: 2M, 500k. Reached, the job pauses instead of going over.">Budget <input class="jobbudget" bind:value={jobBudget} placeholder={crew.job_budget ? `${usd(crew.job_budget)} (per job)` : '$ or tokens'} autocomplete="off" /></label>
              <label class="check" title="Its own branch and git worktree (in a git repository), so it never steps on other jobs or your checkout"><input type="checkbox" class="own-tree" checked={treeChoice ?? treeDefault} onchange={(e) => (treeChoice = e.currentTarget.checked)} /> ⎇ Own worktree</label>
            </div>
          {/if}
        </form>
        <!-- Instructions in a large box. Closing keeps what was typed. -->
        <dialog class="jobdlg" bind:this={dlg} aria-labelledby="jobdlg-title" onclick={(e) => e.target === dlg && dlg?.close()}>
          <form class="add" onsubmit={addJob}>
            <h3 id="jobdlg-title">New job for {crew.name}</h3>
            <input bind:value={title} placeholder="A short title" aria-label="Job title" autocomplete="off"
              oninput={(e) => titleC.refresh(e.currentTarget)} onkeydown={(e) => titleC.key(e, e.currentTarget)} onblur={() => setTimeout(() => (titleC.sugg = []), 150)} />
            <div class="addrow">
              <AccountSelect bind:value={jobAccount} inherit label="Runs on" inheritLabel={`${crew.name}'s account (${accountName(crew.account)})`} />
              <label class="check"><input type="checkbox" bind:checked={pinNew} /> 📌 Pin to sidebar</label>
              <label class="check"><input type="checkbox" bind:checked={jiraOn} onchange={() => (jiraTouched = true)} /> 🎫 Jira ticket</label>
              {#if jiraOn}<input class="jirakey" bind:value={jiraProject} oninput={() => (jiraTouched = true)} placeholder="Project key" autocomplete="off" />
                {#if jiraProject.trim() && jiraProject.trim().toUpperCase() !== (s.settings?.jira_project ?? '')}<button type="button" class="ghost small" onclick={setJiraDefault}>Set as default</button>{/if}{/if}
              <label class="check" title="How hard Claude thinks on this job. Higher uses more of the plan.">Effort <EffortSelect bind:value={jobEffort} /></label>
              <label class="check budgetbox" title="At API prices: $5, or tokens: 2M, 500k. Reached, the job pauses instead of going over.">Budget <input class="jobbudget" bind:value={jobBudget} placeholder={crew.job_budget ? `${usd(crew.job_budget)} (per job)` : '$ or tokens'} autocomplete="off" /></label>
              <label class="check" title="Its own branch and git worktree (in a git repository), so it never steps on other jobs or your checkout"><input type="checkbox" class="own-tree" checked={treeChoice ?? treeDefault} onchange={(e) => (treeChoice = e.currentTarget.checked)} /> ⎇ Own worktree</label>
            </div>
            <Suggestions c={detailsC} onpick={(i) => detailsC.pick(i, detailsBox)} />
            <textarea bind:value={details} bind:this={detailsBox} use:attachable autocomplete="off"
              oninput={() => detailsC.refresh(detailsBox)} onkeydown={(e) => detailsC.key(e, detailsBox)} onblur={() => setTimeout(() => (detailsC.sugg = []), 150)} aria-label="Instructions" placeholder={`Instructions for the job (optional; the title is used if empty). Paste or drop files to attach them. Or just tell ${crew.name} in Chat.`}></textarea>
            <div class="btns">
              <button type="button" class="small ghost" onclick={() => dlg?.close()}>Close</button>
              <button class="primary small" disabled={!title.trim()}>Add to backlog</button>
            </div>
          </form>
        </dialog>
      {/if}
      <Board crew={crew.id} />
    </div>
  </div>
{:else if tab === 'report'}
  <div class="page">
    <div class="page-body">
      <div class="row stats">
        <div class="stat"><b class="blue">{count('doing')}</b><span>doing</span></div>
        <div class="stat"><b>{count('backlog')}</b><span>in backlog</span></div>
        <div class="stat"><b class="green">{count('done')}</b><span>done</span></div>
        <span class="grow"></span>
        <select value={s.doneRange} onchange={(e) => setDoneRange((e.target as HTMLSelectElement).value as DoneRange)} aria-label="Show results from">
          {#each DONE_RANGES as [v, l]}<option value={v}>{l}</option>{/each}
        </select>
        {#if !archived && desk}<button class="small" onclick={askReport}>Ask for a written report</button>{/if}
      </div>
      <p class="muted small">Tokens used: {kTokens(usage.tin)} in, {kTokens(usage.tout)} out, {kTokens(usage.cached)} read from cache (chat and all jobs; cached input costs far less){usage.usd ? ` · ≈ $${usage.usd.toFixed(2)} at API prices` : ''}</p>
      {#snippet section(title: string, jobs: Job[], results: boolean, none: string)}
        <div class="sec">
          <h3>{title}</h3>
          {#each jobs as j (j.id)}
            <div class="rline">
              <div class="row">
                <span>{j.title}</span>
                <span class="muted small">{ago(j.finished_at ?? j.started_at ?? j.created_at)}</span>
                {#if j.failed}<span class="small red">did not finish</span>{/if}
                {#if tokensLine(wsById(j.worker))}<span class="muted small">{tokensLine(wsById(j.worker))}</span>{/if}
                {#if j.worker && wsById(j.worker)}<button class="small ghost" onclick={() => go({ k: 'ws', id: j.worker! })}>Open</button>{/if}
              </div>
              {#if results && j.result}<div class="muted small">{j.result.length > 240 ? j.result.slice(0, 240) + '…' : j.result}</div>{/if}
            </div>
          {:else}
            <p class="muted small">{none}</p>
          {/each}
        </div>
      {/snippet}
      {#if archived}
        {@render section('Past jobs', doneJobs, true, 'No past jobs.')}
      {:else}
        {@render section('Working on', inCol('doing'), false, 'Nothing doing.')}
        {@render section('Results', doneJobs, true, 'Nothing done yet.')}
        {@render section('Up next', inCol('backlog'), false, 'Nothing in the backlog. Add a job on the Board.')}
      {/if}
    </div>
  </div>
{:else if tab === 'memory'}
  <div class="page">
    <div class="page-body">
      <div class="row">
        <span class="muted small" id="memshow">Show:</span>
        {#each s.crews as x (x.id)}
          <button class="small seg" aria-pressed={memWho === x.id} onclick={() => (memWho = x.id)}>{x.name}</button>
        {/each}
      </div>
      <p class="muted">
        {memWho === crew.id
          ? `${crew.name} keeps this file up to date; other crew members can read it.`
          : `${crewById(memWho)?.name ?? 'Their'}'s memory. ${crew.name} can read it but never edits it.`}
      </p>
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
          {#if !archived}<button class="small" onclick={() => run(api('POST', `/api/crew/${crew.id}/look`), "Couldn't make a new look")}>New look</button>{/if}
        </div>
      </div>
      {#if !archived}
        <div class="card">
          <h3>Works in</h3>
          <form class="row" onsubmit={(e) => { e.preventDefault(); saveFolder() }}>
            <input class="grow" bind:value={folder} placeholder="~/projects/my-app" aria-label="Folder" />
            <button class="small" disabled={!folder.trim() || folder === crew.cwd}>Change</button>
          </form>
          <p class="muted small">Where {crew.name} and their jobs work, and what their search covers. Their chat starts a new conversation there; their memory stays.</p>
        </div>
        <div class="card">
          <h3>Worktrees</h3>
          <select class="crew-tree" aria-label="Worktrees" value={crew.worktree == null ? '' : crew.worktree ? 'on' : 'off'} onchange={(e) => { const v = e.currentTarget.value; run(api('POST', `/api/crew/${crew.id}/worktree`, { worktree: v === '' ? null : v === 'on' }), "Couldn't change worktrees") }}>
            <option value="">Settings ({s.settings?.job_worktrees === false ? 'off' : 'on'})</option>
            <option value="on">A worktree per job</option>
            <option value="off">Jobs in the folder itself</option>
          </select>
          <p class="muted small">In a git repository, each of {crew.name}'s jobs runs on its own branch in its own git worktree, so jobs at once never step on each other or on your checkout. A job can still say otherwise.</p>
        </div>
        <div class="card budgets">
          <h3>Budget</h3>
          <form class="row" onsubmit={(e) => { e.preventDefault(); saveBudgets() }}>
            <label class="field">Per job <input bind:value={budgetJob} placeholder="none" aria-label="Budget per job" /><span class="muted small">{said(budgetJob)}</span></label>
            <label class="field">Per day <input bind:value={budgetDay} placeholder="none" aria-label="Budget per day" /><span class="muted small">{said(budgetDay)}</span></label>
            <button class="small">Save</button>
          </form>
          <p class="muted small">At API prices ($5) or in tokens (2M). Per job: for each of {crew.name}'s jobs without a budget of its own. Per day: all of their work today (their chat and jobs). Reached, the work pauses instead of going over.</p>
        </div>
        {#if s.accounts.length > 1}
          <div class="card">
            <h3>Account</h3>
            <select aria-label="Account" value={crew.account ?? ''} onchange={(e) => run(api('POST', `/api/crew/${crew.id}/account`, { account: e.currentTarget.value || null }), "Couldn't change the account")}>
              <option value="">Settings ({accountName(s.settings?.account)})</option>
              <option value="auto">{s.settings?.accounts_in_order ? 'Auto: the first in your order' : 'Auto: the most room left when each job starts'}</option>
              {#each s.accounts as a}<option value={a.id}>{a.name}</option>{/each}
            </select>
            <p class="muted small">The account {crew.name}'s new jobs start on (a job can pick another). Auto keeps them going when one account runs low: each job takes {s.settings?.accounts_in_order ? 'the first account in your order with plan left' : 'the account with the most room left'}, within your caps, and a job that hits its limit moves on by itself.</p>
          </div>
        {/if}
      {/if}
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
          {@const nv = proposal ? (Object.values(proposal.traits)[i] as number) : v}
          <div class="trait">
            <span>{t.name}</span>
            <div class="bar"><i style="width: {v * 10}%"></i>{#if nv !== v}<i class="next" style="width: {nv * 10}%"></i>{/if}</div>
            <span class="muted small">{#if nv !== v}<s>{v <= 3 ? t.low : v >= 7 ? t.high : 'in between'}</s> → <b class="changed">{nv <= 3 ? t.low : nv >= 7 ? t.high : 'in between'}</b>{:else}{v <= 3 ? t.low : v >= 7 ? t.high : 'in between'}{/if}</span>
          </div>
        {/each}
        {#if !archived}
          <!-- Changed in words; Claude proposes, you apply. -->
          <form class="row" onsubmit={suggestCharacter}>
            <input class="grow" bind:value={charAsk} aria-label={`Change ${crew.name}'s character`} placeholder={`Change ${crew.name}: e.g. "less formal, a bit of humor", "also reviews infra changes"`} />
            <button class="small" disabled={!charAsk.trim() || charBusy}>{charBusy ? 'Asking Claude…' : 'Suggest'}</button>
          </form>
          {#if proposal}
            <div class="proposal">
              <p><b>{proposal.why || 'Proposed change'}</b></p>
              {#if proposal.preset !== crew.preset}<p class="small">Preset: <s>{crew.preset}</s> → <b class="changed">{proposal.preset}</b></p>{/if}
              {#if proposal.brief !== crew.brief}<p class="small">Role: <s>{crew.brief || '(none)'}</s> → <b class="changed">{proposal.brief}</b></p>{/if}
              <div class="row">
                <button class="primary small" onclick={applyCharacter}>Apply</button>
                <button class="small ghost" onclick={() => (proposal = null)}>Discard</button>
              </div>
              <p class="muted small">{crew.name}'s chat picks it up when Claude next starts (now, if idle). New jobs use it; running ones keep theirs.</p>
            </div>
          {/if}
        {/if}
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
  .trait .bar {
    position: relative;
  }
  .trait .bar i.next {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    background: var(--accent);
    opacity: 0.45;
  }
  .changed {
    color: var(--accent);
  }
  .proposal {
    border: 1px solid var(--accent);
    border-radius: 8px;
    padding: 8px 12px;
    margin-top: 8px;
  }
  .proposal p {
    margin: 4px 0;
  }
  .addrow {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
  }
  @media (max-width: 560px) {
    .addrow input:not([type='checkbox']):not(.jirakey):not(.jobbudget) {
      flex: 1 1 100%;
    }
  }
  .addrow .check {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    white-space: nowrap;
  }
  .addrow input:not([type='checkbox']) {
    flex: 1;
    min-width: 0;
  }
  .jobdlg {
    width: min(860px, calc(100vw - 32px));
    max-height: calc(100vh - 32px);
    background: var(--panel);
    color: inherit;
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 16px;
  }
  .jobdlg::backdrop {
    background: rgb(0 0 0 / 0.55);
  }
  .jobdlg h3 {
    margin: 0;
    font-size: var(--fs-lg);
  }
  .jobdlg textarea {
    height: 55vh;
    resize: vertical;
  }
  .jobdlg .btns {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .tabwrap {
    position: relative;
    flex: none;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
  }
  .tabwrap.more::after {
    content: '';
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    width: 40px;
    pointer-events: none;
    background: linear-gradient(to right, transparent, var(--panel));
  }
  .tabs {
    display: flex;
    gap: 4px;
    padding: 6px 12px;
    overflow-x: auto;
  }
  .tabs button {
    display: flex;
    gap: 6px;
    align-items: center;
    flex: none;
  }
  .badge {
    background: var(--purple);
    color: var(--on-accent);
    font-size: var(--fs-xs);
    font-weight: 700;
    border-radius: 9px;
    padding: 0 6px;
  }
  .now {
    padding: 8px 12px;
    border-bottom: 1px solid var(--border);
    flex: none;
  }
  .now .label {
    font-weight: 600;
    margin-top: 0;
    font-size: var(--fs-xs);
    color: var(--muted);
    margin-bottom: 6px;
  }
  .cards {
    display: flex;
    gap: 8px;
    overflow-x: auto;
    -webkit-overflow-scrolling: touch;
  }
  .nowcard .bar {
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
  .nowcard .bar.paused {
    background: var(--orange);
    animation: none;
  }
  @keyframes slide {
    from {
      background-position: -40% 0;
    }
    to {
      background-position: 140% 0;
    }
  }
  .live {
    font-size: var(--fs-xs);
    color: var(--blue);
  }
  .nowcard code {
    display: block;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .nowcard .one {
    display: block;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .nowsteps {
    height: calc(3 * 1.45em + 4px);
    overflow: hidden;
    font-size: var(--fs-xs);
  }
  .nowcard code.last {
    color: var(--fg);
  }
  .nowcard {
    position: relative;
    overflow: hidden;
    cursor: pointer;
    flex: none;
    width: 280px;
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
  }
  .nowcard.waiting {
    border-color: var(--orange);
  }
  .nowcard code {
    font-size: var(--fs-xs);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .nowcard button {
    align-self: flex-start;
  }
  .q {
    font-size: 13px;
    font-weight: 600;
  }
  .act {
    font-size: var(--fs-xs);
    color: var(--blue);
  }
  .act.waiting {
    color: var(--orange);
  }
  .stats {
    gap: 10px;
  }
  .stat {
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 8px 14px;
    display: flex;
    flex-direction: column;
  }
  .stat b {
    font-size: 22px;
  }
  .stat span {
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .blue {
    color: var(--blue);
  }
  .orange {
    color: var(--orange);
  }
  .green {
    color: var(--green);
  }
  .red {
    color: var(--red);
  }
  .sec {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .rline {
    display: flex;
    flex-direction: column;
    gap: 2px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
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
    font-size: var(--fs-sm);
  }
  .trait {
    display: grid;
    grid-template-columns: 90px 1fr minmax(0, 150px);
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
  .jirakey { width: 7.5em; text-transform: uppercase; }
</style>
