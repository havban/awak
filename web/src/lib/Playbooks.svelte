<script lang="ts">
  import { onMount } from 'svelte'
  import { api, confirmAsk, go, run, s, shortPath, toast, type PlaybookDraft } from './store.svelte'
  import TopBar from './TopBar.svelte'
  import KnowledgeTabs from './KnowledgeTabs.svelte'
  import RepeatCards from './RepeatCards.svelte'

  // Playbooks (playbooks.rs): saved multi-step workflows, run on one
  // repository or many as crew jobs; their runs (repository × step, cost);
  // drafts learned from repetitive work (learn.rs) to review.
  type Step = { title: string; prompt: string; run: string | null; gate: boolean; model: string | null }
  type Param = { name: string; description: string; default: string }
  type Playbook = { name: string; description: string; params: Param[]; steps: Step[]; model: string | null; learned: { from: string[]; usd: number; tokens: number } | null; scripts: string[]; has_skill: boolean; todo: string[] }
  type StepLog = { state: 'pending' | 'running' | 'done' | 'scripted' | 'failed'; output: string; reply: string; usd: number; tokens: number }
  type Lane = { repo: string; job: string | null; step: number; state: 'queued' | 'running' | 'gate' | 'done' | 'failed' | 'stopped'; steps: StepLog[] }
  type Run = { id: string; playbook: Playbook; params: Record<string, string>; model: string | null; concurrency: number; pilot: number; pilot_ok: boolean; stopped: boolean; lanes: Lane[]; created_at: string }
  type Dialog = { playbook: Playbook; repos: { path: string; on: boolean }[]; params: Record<string, string>; model: string; concurrency: number; pilot: number; crew: string; add: string; error: string }

  let list = $state<Playbook[] | null>(null)
  let bad = $state<{ name: string; error: string }[]>([])
  let runs = $state<Run[]>([])
  let costs = $state<Record<string, [number, number][]>>({})
  let mode = $state<'list' | 'edit' | 'run' | 'review'>('list')
  let editing = $state<string | null>(null)
  let text = $state('')
  let problem = $state<string | null>(null)
  let shown = $state<string | null>(null)
  let draftId = $state<string | null>(null)
  let dialog = $state<Dialog | null>(null)

  async function refresh() {
    const r = await run(api<{ playbooks: Playbook[]; bad: { name: string; error: string }[]; runs: Run[]; costs: Record<string, [number, number][]>; drafts: PlaybookDraft[]; suggestions: any[] }>('POST', '/api/playbooks'))
    if (r) {
      list = r.playbooks
      bad = r.bad
      runs = r.runs
      costs = r.costs
      s.playbookDrafts = r.drafts
      s.repeats = r.suggestions
    }
  }
  onMount(() => {
    refresh()
    // "Review the draft" on the Team board opens it here.
    const d = sessionStorage.getItem('awak-review-draft')
    if (d) {
      sessionStorage.removeItem('awak-review-draft')
      review(d)
    }
  })
  // Runs move on while the page is open.
  $effect(() => {
    if (s.playbookTick) refresh()
  })

  let timer: ReturnType<typeof setTimeout> | undefined
  function check() {
    clearTimeout(timer)
    timer = setTimeout(async () => {
      const r = await api<{ error: string | null }>('POST', '/api/playbooks/save', { text, check: true }).catch(() => null)
      problem = r?.error ?? null
    }, 300)
  }
  const BLANK = '---\nname: my-playbook\ndescription: What it does, and when to use it.\nparam.example: What the value is | its default\n---\nWhat the agent should know first: the goal, what to watch for.\n\n## First step\nWhat the agent does in this step ({example}).\n\n## Check\n@gate\nRun the build and the tests.\n'
  function create() {
    editing = null
    text = BLANK
    problem = null
    mode = 'edit'
  }
  async function edit(name: string) {
    const r = await run(api<{ text: string }>('POST', '/api/playbooks/text', { name }))
    if (r) {
      editing = name
      text = r.text
      problem = null
      mode = 'edit'
    }
  }
  async function save() {
    try {
      const p = await api<Playbook>('POST', '/api/playbooks/save', { text, previous: editing })
      toast({ ws: null, title: `Saved ${p.name}`, body: '' })
      mode = 'list'
      refresh()
    } catch (e: any) {
      problem = e.message
    }
  }
  async function remove(name: string) {
    if (!(await confirmAsk({ title: `Delete playbook “${name}”?`, body: "Its steps and scripts are deleted. This can't be undone.", confirm: 'Delete', cancel: 'Keep', danger: true }))) return
    if ((await run(api('POST', '/api/playbooks/delete', { name }), "Couldn't delete the playbook")) === undefined) return
    mode = 'list'
    refresh()
  }

  async function openDialog(name: string) {
    opener = document.activeElement as HTMLElement | null
    const r = await run(api<Omit<Dialog, 'crew' | 'add' | 'error'>>('POST', '/api/playbooks/dialog', { name }), "Couldn't open the playbook")
    if (r) dialog = { ...r, crew: '', add: '', error: '' }
  }
  /** The Run dialog is a native modal: Esc closes it, focus comes back to Run…. */
  let opener: HTMLElement | null = null
  function modal(el: HTMLDialogElement) {
    el.showModal()
    return {
      destroy() {
        opener?.focus?.()
        opener = null
      },
    }
  }
  function addRepo() {
    if (!dialog || !dialog.add.trim()) return
    const p = dialog.add.trim()
    dialog.repos = [{ path: p, on: true }, ...dialog.repos.filter((x) => x.path !== p)]
    dialog.add = ''
  }
  async function start() {
    if (!dialog) return
    try {
      const r = await api<Run>('POST', '/api/playbooks/run', {
        playbook: dialog.playbook.name,
        repos: dialog.repos.filter((x) => x.on).map((x) => x.path),
        params: dialog.params,
        crew: dialog.crew || null,
        model: dialog.model,
        concurrency: Number(dialog.concurrency) || null,
        pilot: Number(dialog.pilot) || 0,
      })
      dialog = null
      await refresh()
      shown = r.id
      mode = 'run'
    } catch (e: any) {
      if (dialog) dialog.error = e.message
    }
  }
  const ticked = $derived(dialog ? dialog.repos.filter((x) => x.on).length : 0)

  const current = $derived(runs.find((r) => r.id === shown) ?? null)
  const name = (p: string) => p.split('/').filter(Boolean).at(-1) ?? p
  const k = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1000 ? `${Math.floor(n / 1000)}k` : `${n}`)
  function costLine(usd: number, tokens: number, p: Playbook) {
    let t = `$${usd.toFixed(2)} · ${k(tokens)} tokens`
    if (p.learned && p.learned.usd > 0 && usd > 0) t += ` · ${usd >= p.learned.usd ? '+' : ''}${Math.round(100 * (usd / p.learned.usd - 1))}% vs $${p.learned.usd.toFixed(2)} by hand`
    return t
  }
  function summary(r: Run) {
    const n = (st: Lane['state']) => r.lanes.filter((l) => l.state === st).length
    const parts: string[] = []
    for (const [st, what] of [['done', 'done'], ['running', 'running'], ['gate', 'wait for your OK'], ['failed', 'failed'], ['stopped', 'stopped'], ['queued', 'to go']] as const) if (n(st)) parts.push(`${n(st)} ${what}`)
    return parts.join(' · ')
  }
  const finished = (r: Run) => r.lanes.every((l) => ['done', 'failed', 'stopped'].includes(l.state))
  const pilotWaiting = (r: Run) => !r.stopped && r.pilot > 0 && !r.pilot_ok && r.lanes.some((l) => l.state === 'queued') && r.lanes.filter((l) => l.state !== 'queued').every((l) => ['done', 'failed', 'stopped'].includes(l.state))
  const MARK: Record<StepLog['state'], string> = { pending: '·', running: '… working', done: '✓ done', scripted: '⚙ by script', failed: '✗ failed' }
  const STATE: Record<Lane['state'], string> = { queued: 'waiting its turn', running: 'running', gate: 'waits for your OK', done: 'done', failed: 'failed', stopped: 'stopped' }
  const act = async (r: Run, what: string, repo?: string) => {
    await run(api('POST', `/api/playbooks/runs/${r.id}/${what}`, { repo: repo ?? null }))
    if (what === 'forget') mode = 'list'
    refresh()
  }
  const worker = (l: Lane) => s.jobs.find((j: any) => j.id === l.job)?.worker ?? null

  const draft = $derived(s.playbookDrafts.find((d) => d.id === draftId) ?? null)
  function review(id: string) {
    const d = s.playbookDrafts.find((x) => x.id === id)
    if (!d) return
    draftId = id
    text = d.text
    problem = null
    mode = 'review'
  }
  async function saveDraft(d: PlaybookDraft, thenRun: boolean) {
    try {
      const p = await api<Playbook>('POST', `/api/playbooks/drafts/${d.id}/save`, { text })
      toast({ ws: null, title: `Saved ${p.name}`, body: d.skill ? 'Its skill waits under Knowledge → Skills too.' : '' })
      mode = 'list'
      await refresh()
      if (thenRun) openDialog(p.name)
    } catch (e: any) {
      problem = e.message
    }
  }
  async function discardDraft(d: PlaybookDraft) {
    await run(api('POST', `/api/playbooks/drafts/${d.id}/discard`))
    mode = 'list'
  }
</script>

<TopBar title="Knowledge" sub="Playbooks: saved multi-step workflows, run on one repository or many at once" />
<div class="page">
  <div class="page-body wide">
    <KnowledgeTabs on="playbooks" />
    {#if mode === 'list'}
      <p class="muted small">Each repository becomes a crew job; its steps go to the job's chat one at a time. A step can be a command awak runs itself, and can wait for your OK.</p>
      <RepeatCards onreview={review} />
      {#if s.playbookDrafts.length}
        <h3>Drafts to review</h3>
        {#each s.playbookDrafts.slice().reverse() as d (d.id)}
          <section class="card draft">
            <div class="row"><code class="name grow">{d.name}</code><span class="muted small">from {d.chat}</span></div>
            <p>{d.description}</p>
            <p class="small from">{[d.scripts.length ? `scripts: ${d.scripts.map((x) => x[0]).join(', ')}` : '', d.skill ? 'a skill' : '', d.todo.length ? `${d.todo.length} repositories left to do` : ''].filter(Boolean).join(' · ')}</p>
            <div class="row"><button class="small primary" onclick={() => review(d.id)}>Review</button><span class="grow"></span><button class="small ghost" onclick={() => discardDraft(d)}>Discard</button></div>
          </section>
        {/each}
      {/if}
      {#if runs.length}
        <h3>Runs</h3>
        {#each runs.slice().reverse().slice(0, 8) as r (r.id)}
          <button class="ghost runrow" onclick={() => ((shown = r.id), (mode = 'run'))}>
            <code class="name">{r.playbook.name}</code><span class="muted small">{r.lanes.length} repositories</span><span class="grow"></span><span class="small" class:warn-text={r.lanes.some((l) => l.state === 'gate') || pilotWaiting(r)}>{summary(r)}</span>
          </button>
        {/each}
      {/if}
      <div class="row"><h3 class="grow">Playbooks</h3><button class="small" onclick={create}>New playbook</button></div>
      {#if list === null}<p class="muted">Loading…</p>{:else if !list.length && !bad.length}<p class="muted">No playbooks yet. Press New playbook, or let awak learn one from repeated jobs.</p>{/if}
      {#each list ?? [] as p (p.name)}
        <section class="card pb">
          <div class="grow">
            <code class="name">{p.name}</code>
            <p>{p.description}</p>
            <p class="muted small">{p.steps.length} steps{p.params.length ? ` · ${p.params.map((x) => `{${x.name}}`).join(' ')}` : ''}{p.steps.some((x) => x.run) ? ' · scripted steps' : ''}{p.steps.some((x) => x.gate) ? ' · waits for your OK' : ''}{p.learned ? ` · learned from ${p.learned.from.length} repos ($${p.learned.usd.toFixed(2)} each by hand)` : ''}</p>
          </div>
          <button class="small ghost" onclick={() => edit(p.name)}>Edit</button>
          <button class="small primary" onclick={() => openDialog(p.name)}>Run…</button>
        </section>
      {/each}
      {#each bad as b (b.name)}
        <div class="row"><code class="err-text">{b.name}</code><span class="muted small grow">{b.error.replaceAll('\n', '; ')}</span><button class="small ghost" onclick={() => edit(b.name)}>Edit</button></div>
      {/each}
    {:else if mode === 'edit'}
      <div class="row"><button class="small ghost" onclick={() => (mode = 'list')}>‹ Playbooks</button><h3 class="grow">{editing ? `Edit ${editing}` : 'New playbook'}</h3></div>
      <p class="muted small">Front matter: name, description, <code>param.&lt;name&gt;: &lt;what&gt; | &lt;default&gt;</code>, and optionally model, concurrency, pilot. Then the text the agent gets first, and a <code>## </code> section per step. At a step's top: <code>@run: &lt;command&gt;</code> (awak runs it; a step with only a command needs no agent), <code>@gate</code> (waits for your OK), <code>@model: &lt;model&gt;</code>. <code>{'{repo}'}</code>, <code>{'{repo_name}'}</code> and <code>{'{scripts}'}</code> are filled in.</p>
      <textarea class="editor" bind:value={text} oninput={check} spellcheck="false" aria-label="playbook.md"></textarea>
      {#if problem}<pre class="err-text">{problem}</pre>{:else}<p class="small ok-text">Reads well.</p>{/if}
      <div class="row"><button class="small primary" onclick={save}>Save</button><button class="small ghost" onclick={() => (mode = 'list')}>Cancel</button><span class="grow"></span>{#if editing}<button class="small danger" onclick={() => remove(editing!)}>Delete…</button>{/if}</div>
    {:else if mode === 'review' && draft}
      <div class="row"><button class="small ghost" onclick={() => (mode = 'list')}>‹ Playbooks</button><h3 class="grow">Review {draft.name}</h3></div>
      <p class="muted small">Drafted by {draft.chat} from the finished runs. Edit what needs it, then save it as a playbook.</p>
      {#if draft.learned}<p class="small">Learned from {draft.learned.from.length} repositories: ${draft.learned.usd.toFixed(2)} and {k(draft.learned.tokens)} tokens each, by hand.</p>{/if}
      {#if draft.recommend}<section class="card rec"><p class="ok-text">{draft.recommend}</p><p class="muted small">{draft.model ? `Model for the rest: ${draft.model}` : 'No model picked yet.'}</p></section>{/if}
      <h4>playbook.md</h4>
      <textarea class="editor" bind:value={text} oninput={check} spellcheck="false"></textarea>
      {#if problem}<pre class="err-text">{problem}</pre>{/if}
      {#each draft.scripts as [n, t] (n)}<h4>scripts/{n}</h4><pre>{t}</pre>{/each}
      {#if draft.skill}<h4>SKILL.md (also offered on the Skills page)</h4><pre>{draft.skill}</pre>{/if}
      <div class="row">
        <button class="small primary" onclick={() => saveDraft(draft!, true)}>{draft.todo.length ? `Save and run on the ${draft.todo.length} left…` : 'Save and run…'}</button>
        <button class="small" onclick={() => saveDraft(draft!, false)}>Save</button>
        <span class="grow"></span>
        <button class="small ghost" onclick={() => discardDraft(draft!)}>Discard</button>
      </div>
    {:else if mode === 'run' && current}
      {@const r = current}
      {@const c = costs[r.id] ?? []}
      {@const done = r.lanes.map((l, i) => [l, c[i] ?? [0, 0]] as const).filter(([l]) => l.state === 'done')}
      <div class="row"><button class="small ghost" onclick={() => (mode = 'list')}>‹ Playbooks</button><h3 class="grow">{r.playbook.name} · run {r.id}</h3></div>
      <p>{summary(r)}</p>
      <p class="muted small">{r.concurrency} at a time{r.model ? ` · model ${r.model}` : ''}{r.pilot ? ` · pilot of ${r.pilot}` : ''}{Object.keys(r.params).length ? ` · ${Object.entries(r.params).map(([a, b]) => `${a} = ${b}`).join(', ')}` : ''}</p>
      {#if done.length}
        <p class="small ok-text avg">Average per repository: {costLine(done.reduce((a, [, x]) => a + x[0], 0) / done.length, Math.round(done.reduce((a, [, x]) => a + x[1], 0) / done.length), r.playbook)}</p>
      {/if}
      <div class="row">
        {#if r.lanes.some((l) => l.state === 'gate')}<button class="small primary" onclick={() => act(r, 'ok')}>OK all waiting</button>{/if}
        {#if pilotWaiting(r)}<button class="small primary" onclick={() => act(r, 'continue')}>Pilot done: run the other {r.lanes.filter((l) => l.state === 'queued').length}</button>{/if}
        {#if !finished(r) && !r.stopped}<button class="small danger" onclick={() => act(r, 'stop')}>Stop the run</button>{:else}<button class="small ghost" onclick={() => act(r, 'forget')}>Remove from the list</button>{/if}
      </div>
      <div class="grid-wrap">
        <table class="grid">
          <thead><tr><th>Repository</th>{#each r.playbook.steps as st, i (i)}<th>{i + 1}. {st.title}{st.gate ? ' ⏸' : ''}</th>{/each}<th>Cost</th><th></th></tr></thead>
          <tbody>
            {#each r.lanes as l, i (l.repo)}
              <tr>
                <td><code title={l.repo}>{name(l.repo)}</code><div class="small st-{l.state}">{STATE[l.state]}</div></td>
                {#each l.steps as st, j (j)}<td class="small mk-{st.state}" title={st.output || st.reply}>{l.state === 'gate' && j === l.step ? '⏸ your OK' : MARK[st.state]}{st.usd > 0 ? ` $${st.usd.toFixed(2)}` : ''}</td>{/each}
                <td class="small">{(c[i]?.[1] ?? 0) > 0 ? costLine(c[i][0], c[i][1], r.playbook) : '—'}</td>
                <td class="acts">
                  {#if l.state === 'gate'}<button class="small primary" onclick={() => act(r, 'ok', l.repo)}>OK</button>{/if}
                  {#if worker(l)}<button class="small ghost" onclick={() => go({ k: 'ws', id: worker(l)! })}>Chat</button>{/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <button class="small ghost" onclick={() => (mode = 'list')}>‹ Playbooks</button>
    {/if}
  </div>
</div>

{#if dialog}
  <dialog class="dialog card" aria-labelledby="pbrun-title" use:modal
    oncancel={(e) => { e.preventDefault(); dialog = null }}
    onclick={(e) => { const r = e.currentTarget.getBoundingClientRect(); if (e.target === e.currentTarget && (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)) dialog = null }}>
      <h3 id="pbrun-title">Run {dialog.playbook.name}</h3>
      <p class="muted small">{dialog.playbook.description}</p>
      {#each dialog.playbook.params as p (p.name)}
        <label class="param"><code>{`{${p.name}}`}</code><input bind:value={dialog.params[p.name]} placeholder={p.description} aria-label={`${p.name}: ${p.description}`} /></label>
      {/each}
      <h4>Repositories · {ticked} ticked</h4>
      <div class="repos">
        {#each dialog.repos as r (r.path)}<label class="check"><input type="checkbox" bind:checked={r.on} /> {shortPath(r.path)}</label>{/each}
        {#if !dialog.repos.length}<p class="muted small">No folders known yet: add one below.</p>{/if}
      </div>
      <div class="row"><input class="grow" bind:value={dialog.add} placeholder="~/projects/another-repo" aria-label="Add a repository folder" onkeydown={(e) => e.key === 'Enter' && addRepo()} /><button class="small" onclick={addRepo}>Add</button></div>
      <div class="opts">
        <label>Crew member<select bind:value={dialog.crew}><option value="">The least busy, per job</option>{#each s.crews.filter((c: any) => !c.archived_at) as c (c.id)}<option value={c.id}>{c.name}</option>{/each}</select></label>
        <label class="grow">Model (empty: the crew worker model)<input bind:value={dialog.model} /></label>
        <label>At once<input type="number" min="1" max="20" bind:value={dialog.concurrency} /></label>
        <label>Pilot first<input type="number" min="0" bind:value={dialog.pilot} /></label>
      </div>
      {#if dialog.playbook.learned}<p class="small ok-text">By hand it cost ${dialog.playbook.learned.usd.toFixed(2)} per repository; the run view compares.</p>{/if}
      {#if dialog.error}<p class="small err-text">{dialog.error}</p>{/if}
      <div class="row"><button class="small primary" onclick={start}>Run on {ticked} {ticked === 1 ? 'repository' : 'repositories'}</button><span class="grow"></span><button class="small ghost" onclick={() => (dialog = null)}>Cancel</button></div>
  </dialog>
{/if}

<style>
  .page-body {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  h3,
  h4,
  p {
    margin: 0;
  }
  .name {
    color: var(--blue);
    font-size: 14px;
  }
  .from,
  .ok-text {
    color: var(--green);
  }
  .from {
    color: var(--accent);
  }
  .err-text {
    color: var(--red);
  }
  .warn-text {
    color: var(--orange);
  }
  .draft {
    border-color: var(--orange);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .rec {
    border-color: var(--green);
  }
  .pb {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .pb p {
    margin-top: 2px;
  }
  .runrow {
    display: flex;
    align-items: center;
    gap: 10px;
    text-align: left;
    min-width: 0;
  }
  .editor {
    width: 100%;
    box-sizing: border-box;
    min-height: 380px;
    font-family: var(--mono);
    font-size: 13px;
  }
  pre {
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 10px;
    font-size: var(--fs-xs);
    white-space: pre-wrap;
    word-break: break-word;
    margin: 0;
  }
  .grid-wrap {
    overflow-x: auto;
    max-width: 100%;
  }
  .grid {
    border-collapse: collapse;
    font-size: 13px;
  }
  .grid th,
  .grid td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }
  .mk-done,
  .mk-scripted,
  .st-done {
    color: var(--green);
  }
  .mk-running,
  .st-running {
    color: var(--blue);
  }
  .mk-failed,
  .st-failed {
    color: var(--red);
  }
  .st-gate {
    color: var(--orange);
  }
  .acts {
    display: flex;
    gap: 4px;
  }
  .dialog::backdrop {
    background: rgba(0, 0, 0, 0.55);
  }
  .dialog {
    color: inherit;
    padding: 12px 14px;
    width: min(640px, calc(100vw - 24px));
    max-height: 92vh;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 10px;
    box-sizing: border-box;
  }
  .param {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .param input {
    flex: 1;
    min-width: 0;
  }
  .repos {
    max-height: 220px;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .check {
    display: flex;
    gap: 6px;
    align-items: center;
    font-size: 13px;
    word-break: break-all;
  }
  .opts {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }
  .opts label {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: var(--fs-xs);
  }
  .opts input[type='number'] {
    width: 70px;
  }
</style>
