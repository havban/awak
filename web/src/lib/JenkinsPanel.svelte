<script lang="ts">
  // A Jenkins run or job beside the chat (jenkins_page.rs,
  // /api/jenkins/page): a run's result, stages, parameters and the end of
  // its log, read again while it runs; a job's newest runs, a folder's jobs.
  import { untrack } from 'svelte'
  import { api, go, s } from './store.svelte'

  let { url }: { url: string } = $props()

  type Head = { url: string; name: string; state: string; started: number; ms: number }
  interface Run { head: Head; expected_ms: number; job: string; causes: string[]; description: string; params: [string, string][]; stages: { name: string; state: string; ms: number }[]; tests: [number, number] | null; artifacts: [string, string][]; prs: string[]; log: string; log_cut: boolean; log_size: number; log_error: string | null }
  interface Listing { url: string; name: string; description: string; runs: Head[]; jobs: [string, string, string][] }

  let run = $state<Run | null>(null)
  let job = $state<Listing | null>(null)
  let miss = $state<{ message: string; setup: boolean } | null>(null)
  /** A later reading that failed: what was read before stays. */
  let stale = $state('')
  let more = $state(false)
  let asking = $state(false)
  let stopping = $state('')
  let logEl = $state<HTMLElement | null>(null)
  let turn = 0

  async function load(fresh: boolean) {
    const mine = ++turn
    if (fresh) {
      run = job = miss = null
      more = asking = false
      stopping = ''
    }
    try {
      const r: any = await api('POST', '/api/jenkins/page', { url, more, size: run?.log_size ?? 0 })
      if (mine !== turn) return
      stale = ''
      if (r.miss) {
        if (run || job) stale = r.miss.message
        else miss = r.miss
      } else {
        // At the log's end: stays there as it grows.
        const end = !logEl || logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 40
        run = r.page.run ?? null
        job = r.page.job ?? null
        if (end) requestAnimationFrame(() => { if (logEl) logEl.scrollTop = logEl.scrollHeight })
      }
    } catch (e: any) {
      if (mine !== turn) return
      if (run || job) stale = e?.message ?? String(e)
      else miss = { message: e?.message ?? String(e), setup: false }
    }
  }
  $effect(() => {
    void url
    // Only another link starts anew, not what the reading brings.
    untrack(() => load(true))
    return () => { turn++ }
  })
  // While it runs, every 5 seconds (not in a hidden window).
  const running = $derived(run?.head.state === 'running')
  $effect(() => {
    if (!running) return
    const t = setInterval(() => { if (!document.hidden) load(false) }, 5000)
    return () => clearInterval(t)
  })
  async function stop() {
    asking = false
    stopping = 'Stopping…'
    try {
      await api('POST', '/api/jenkins/stop', { url })
      load(false)
    } catch (e: any) {
      stopping = e?.message ?? String(e)
    }
  }
  /** As jenkins_page.rs took. */
  function took(ms: number) {
    const n = Math.floor(ms / 1000)
    if (n < 60) return `${n} s`
    if (n < 3600) return n % 60 ? `${Math.floor(n / 60)} min ${n % 60} s` : `${n / 60} min`
    return `${Math.floor(n / 3600)} h ${Math.floor((n % 3600) / 60)} min`
  }
  const when = (t: number) => new Date(t).toLocaleString([], { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })
  const short = (pr: string) => pr.replace(/^https:\/\/github\.com\/[\w.-]+\/([\w.-]+)\/pull\/(\d+).*/, '$1#$2')
  const num = (u: string) => u.split('/').pop()
</script>

<div class="item">
  <div class="tools">
    <button class="small ghost" onclick={() => load(!run && !job)}>↻ Refresh</button>
    <a class="btnlink small" href={url} target="_blank" rel="noopener noreferrer" data-browser>Open in browser ↗</a>
  </div>
  {#if miss}
    <p class="small" class:warn={miss.setup} class:err={!miss.setup}>{miss.message}</p>
    {#if miss.setup}
      <p class="muted small">awak signs in with <code>JENKINS_USER</code> and <code>JENKINS_TOKEN</code> from the environment it runs in, and only at the Jenkins in <code>JENKINS_URL</code> (that not set: the one your review job is on). It stores no token.</p>
      <div class="tools left"><button class="small" onclick={() => { s.settingsTab = 'accounts'; go({ k: 'settings' }) }}>Jenkins settings</button></div>
    {/if}
  {:else if run}
    <div class="head">
      <div class="title">{run.head.name}</div>
      <div class="line"><span class="pill {run.head.state}">{run.head.state}</span><span class="muted small">{when(run.head.started)} · {took(run.head.ms)}{running && run.expected_ms ? ` of about ${took(run.expected_ms)}` : ''}</span>
        <span class="grow"></span>
        {#if running}
          {#if asking}<span class="small">Stop this run?</span><button class="small danger" onclick={stop}>Stop it</button><button class="small ghost" onclick={() => (asking = false)}>Keep it</button>
          {:else}<button class="small" disabled={stopping === 'Stopping…'} onclick={() => (asking = true)}>Stop run</button>{/if}
        {/if}
      </div>
    </div>
    {#if stopping && (running || stopping !== 'Stopping…')}<p class="small muted">{stopping}</p>{/if}
    {#if stale}<p class="small warn">Not up to date: {stale}</p>{/if}
    <dl class="facts small">
      {#if run.causes.length}<dt>Started</dt><dd>{run.causes.join('; ')}</dd>{/if}
      <dt>Job</dt><dd><a href={run.job}>All its runs</a></dd>
      {#if run.tests}<dt>Tests</dt><dd class:err={run.tests[0] > 0}>{run.tests[0]} failed of {run.tests[1]}</dd>{/if}
      {#if run.prs.length}<dt>For</dt><dd>{#each run.prs as p (p)}<a class="sp" href={p}>{short(p)}</a>{/each}</dd>{/if}
    </dl>
    {#if run.description}<div class="desc small">{run.description}</div>{/if}
    {#if run.stages.length}
      <div class="group"><span class="muted small">Stages</span>
        {#each run.stages as g, i (i)}<div class="stage"><span class="dot {g.state}"></span><span class="grow">{g.name}</span><span class="muted">{g.state === 'success' ? '' : g.state} {g.state === 'skipped' ? '' : took(g.ms)}</span></div>{/each}
      </div>
    {/if}
    {#if run.params.length}
      <details class="small"><summary>Parameters ({run.params.length})</summary>
        <dl class="params">{#each run.params as [k, v] (k)}<dt>{k}</dt><dd>{v || '(empty)'}</dd>{/each}</dl>
      </details>
    {/if}
    {#if run.artifacts.length}
      <details class="small"><summary>Files ({run.artifacts.length})</summary>
        {#each run.artifacts as [n, u] (u)}<a class="rel" href={u} target="_blank" rel="noopener noreferrer" data-browser>{n} ↗</a>{/each}
      </details>
    {/if}
    <div class="line"><b class="small">Log</b>{#if run.log_cut}<span class="muted small">its end only</span>{#if !more}<button class="small ghost" onclick={() => { more = true; load(false) }}>Show more</button>{/if}{/if}</div>
    {#if run.log_error}<p class="muted small">{run.log_error}</p>
    {:else}<!-- svelte-ignore a11y_no_noninteractive_tabindex --><pre class="log" bind:this={logEl} tabindex="0" aria-label="The run's log">{run.log || 'Nothing written yet.'}</pre>{/if}
  {:else if job}
    <div class="head"><div class="title">{job.name}</div></div>
    {#if stale}<p class="small warn">Not up to date: {stale}</p>{/if}
    {#if job.description}<div class="desc small">{job.description}</div>{/if}
    {#if job.jobs.length}
      <div class="group"><span class="muted small">Jobs ({job.jobs.length})</span>
        {#each job.jobs as [n, u, st] (u)}<a class="rel row" href={u}><span class="dot {st}"></span><span class="grow">{n}</span><span class="muted">{st}</span></a>{/each}
      </div>
    {/if}
    {#if job.runs.length}
      <div class="group"><span class="muted small">Newest runs</span>
        {#each job.runs as r (r.url)}<a class="rel row" href={r.url}><span class="dot {r.state}"></span><span class="grow">#{num(r.url)} · {r.state}</span><span class="muted">{when(r.started)} · {took(r.ms)}</span></a>{/each}
      </div>
    {:else if !job.jobs.length}<p class="muted small">No runs yet.</p>{/if}
  {:else}
    <p class="muted small">Reading it from Jenkins…</p>
  {/if}
</div>

<style>
  .item { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .tools { display: flex; justify-content: flex-end; gap: 6px; }
  .tools.left { justify-content: flex-start; }
  .head { display: flex; flex-direction: column; gap: 4px; }
  .line { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .grow { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .title { font-weight: 700; font-size: 15px; overflow-wrap: anywhere; }
  .pill { border: 1px solid currentColor; border-radius: 9px; padding: 0 7px; font-size: var(--fs-xs); color: var(--muted); }
  .pill.success { color: var(--green); }
  .pill.failed { color: var(--red); }
  .pill.unstable { color: var(--orange); }
  .pill.running { color: var(--blue); }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted); flex: none; }
  .dot.success { background: var(--green); }
  .dot.failed { background: var(--red); }
  .dot.unstable { background: var(--orange); }
  .dot.running { background: var(--blue); }
  .facts { display: grid; grid-template-columns: 62px 1fr; gap: 3px 6px; margin: 0; }
  .facts dt, .params dt { color: var(--muted); }
  .facts dd { margin: 0; overflow-wrap: anywhere; }
  .sp { margin-right: 8px; }
  .params { margin: 4px 0 0; }
  .params dd { margin: 0 0 4px; white-space: pre-wrap; overflow-wrap: anywhere; font-family: var(--mono, monospace); }
  .desc { white-space: pre-wrap; overflow-wrap: anywhere; }
  .group { display: flex; flex-direction: column; gap: 1px; }
  .stage { display: flex; gap: 8px; align-items: center; padding: 2px 6px; font-size: var(--fs-sm); }
  .rel { display: block; padding: 3px 6px; color: var(--blue); text-decoration: none; font-size: var(--fs-sm); overflow-wrap: anywhere; }
  .rel.row { display: flex; gap: 8px; align-items: center; }
  summary { cursor: pointer; color: var(--muted); }
  .log { margin: 0; max-height: 60vh; overflow: auto; background: var(--panel2); border: 1px solid var(--border); border-radius: 6px; padding: 8px 10px; font-size: 12px; white-space: pre-wrap; overflow-wrap: anywhere; }
  .err { color: var(--red); }
  .warn { color: var(--orange); }
</style>
