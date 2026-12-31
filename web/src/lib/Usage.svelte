<script lang="ts">
  import { onMount } from 'svelte'
  import { api, ago, kTokens, run, type Forecasts } from './store.svelte'
  import TopBar from './TopBar.svelte'

  type MapSide = { turns: number; input_per_turn: number; new_input_per_turn: number }
  type Sum = { tokens: number; tokens_in: number; tokens_out: number; tokens_cached: number; usd: number }
  type Report = {
    used: Sum
    crew: (Sum & { name: string; active: boolean })[]
    jobs: (Sum & { title: string; crew: string; column: string; updated?: string })[]
    range?: { from: string; to: string } | null
    days_from?: string | null
    estimated_until?: string | null
    accounts?: { id: string; name: string; agent?: string; turns: number; tokens: number; usd: number; five_hour: number; week: number; cap: number; short?: string; long?: string; has_short?: boolean }[]
    accounts_since?: string | null
    agents?: {
      unpriced_note?: string | null
      agents: { agent: string; name: string; plans: { name: string; window: string; holds_usd: number; month_usd: number }[] }[]
      table: { label: string; cells: string[]; best: number | null }[]
      comparable: boolean
      mixed_jobs: number
      enough_jobs: number
    }
    compare: { since: string | null; cli_usd: number; awak_usd: number }
    maps?: { root: string; name: string; built: string; change_pct: number | null; before: MapSide; after: MapSide }[]
    forecasts?: Forecasts
    budgets?: {
      day: { limit: number; used: number } | null
      crew: { id: string; name: string; job: number | null; day: number | null; day_used: number }[]
      jobs: { id: string; title: string; limit: number; used: number; paused: string | null; column: string }[]
      paused: { id: string; name: string; text: string }[]
    }
    saved: { since: string | null; checks: number; tokens: number; usd: number; percent?: number; kinds: { kind: string; label: string; checks: number; tokens: number; usd: number }[]; estimates: { kind: string; label: string; checks?: number; tokens: number; usd: number }[] }
  }

  let r = $state<Report | null>(null)
  // The dates: a preset, or a range (local days, both ends included).
  let preset = $state<'all' | 'today' | '7' | '30' | 'month' | 'custom'>('all')
  const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
  const back = (n: number) => iso(new Date(Date.now() - n * 86_400_000))
  let from = $state(back(6))
  let to = $state(back(0))
  function dates(): { from?: string; to?: string } {
    const now = new Date()
    if (preset === 'today') return { from: back(0), to: back(0) }
    if (preset === '7') return { from: back(6), to: back(0) }
    if (preset === '30') return { from: back(29), to: back(0) }
    if (preset === 'month') return { from: iso(new Date(now.getFullYear(), now.getMonth(), 1)), to: back(0) }
    if (preset === 'custom') return { from: from || undefined, to: to || undefined }
    return {}
  }
  async function refresh() {
    r = (await run(api<Report>('POST', '/api/usage', dates()))) ?? null
  }
  onMount(refresh)
  const short = (d: string) => new Date(`${d}T00:00:00`).toLocaleDateString(undefined, { day: 'numeric', month: 'short' })
  // Dollars and savings are counted from the same day (awak 0.2.59, or the
  // first check); token totals from the first run. A range: its days.
  const since = $derived(
    r?.range
      ? r.range.from === r.range.to
        ? ` on ${short(r.range.from)}`
        : r.range.from.startsWith('0000')
          ? ` until ${short(r.range.to)}`
          : r.range.to.startsWith('9999')
            ? ` since ${short(r.range.from)}`
            : `, ${short(r.range.from)} – ${short(r.range.to)}`
      : r?.compare.since
        ? ` since ${new Date(r.compare.since).toLocaleDateString(undefined, { day: 'numeric', month: 'short' })}`
        : '',
  )
  // Day-by-day counts start on their first day; earlier ones are only in All time.
  const early = $derived(!!r?.range && (!r.days_from || r.range.from < r.days_from))
  const estimated = $derived(!!r?.range && !!r.estimated_until && r.range.from < r.estimated_until)
  const PRESETS: [typeof preset, string][] = [['all', 'All time'], ['today', 'Today'], ['7', '7 days'], ['30', '30 days'], ['month', 'This month'], ['custom', 'Range…']]
  const usd = (n: number) => (n >= 100 ? `$${Math.round(n)}` : `$${n.toFixed(2)}`)
</script>

<TopBar title="Usage" sub="Tokens used, and what awak saved" />
<div class="page">
  <div class="page-body">
    {#if !r}
      <p class="muted">Loading…</p>
    {:else}
      <div class="row dates" role="group" aria-label="Period">
        {#each PRESETS as [k, label] (k)}<button class="small seg" aria-pressed={preset === k} onclick={() => { preset = k; refresh() }}>{label}</button>{/each}
        {#if preset === 'custom'}
          <input type="date" bind:value={from} onchange={refresh} aria-label="From" />
          <span class="muted small">to</span>
          <input type="date" bind:value={to} onchange={refresh} aria-label="To" />
        {/if}
      </div>
      {#if estimated && r.estimated_until}<p class="muted small">Before {short(r.estimated_until)}, each chat's tokens are estimated from its turns per day (awak kept totals only then); checks without AI are counted from {short(r.estimated_until)} on.</p>
      {:else if early}<p class="muted small">Usage by date is counted from {r.days_from ? short(r.days_from) : 'today'} on; All time has everything before.</p>{/if}
      <div class="totals">
        <section class="card total">
          <span class="muted small">Used</span>
          <b class="big">{usd(r.used.usd)}</b>
          <span class="small">at API prices{since} · {kTokens(r.used.tokens)} tokens{r.range ? '' : ' all time'}</span>
        </section>
        <section class="card total saved">
          <span class="muted small">Saved by awak</span>
          <b class="big">{usd(r.saved.usd)} · {r.saved.percent ?? 0}%</b>
          <span class="small">{r.saved.percent ?? 0}% less than without awak, at API prices{since} · {kTokens(r.saved.tokens)} tokens</span>
        </section>
        <section class="card total">
          <span class="muted small">Checks without AI</span>
          <b class="big">{r.saved.checks}</b>
          <span class="small">Claude turns not needed{r.saved.since ? ` since ${ago(r.saved.since)}` : ''}</span>
        </section>
      </div>

      {#if r.forecasts}
        <section class="card outlook">
          <h3>Forecast and budgets</h3>
          <p class="muted small">Each plan window at the pace of recent use (the last hour for short windows; the last day and the window so far for a week or longer).</p>
          {#each r.forecasts.accounts as a}
            {#each a.windows as w}
              <div class="line row"><span class="who">{a.name} · {w.tag}</span><span class="muted small">{Math.round(w.used * 100)}%</span><span class="grow" class:warn={w.outlook === 'runs_out' || w.outlook === 'at_cap'}>{w.text || 'no use lately'}</span></div>
            {/each}
          {/each}
          {#if r.forecasts.day}
            <div class="line row"><span class="who">Day budget</span><span class="grow" class:warn={r.forecasts.day.outlook === 'runs_out' || r.forecasts.day.outlook === 'at_cap'}>{r.forecasts.day.text}</span></div>
          {:else}
            <p class="muted small">No day budget (Settings → Speed and tokens).</p>
          {/if}
          {#each r.budgets?.crew ?? [] as c}
            <div class="line row"><span class="who">{c.name}</span><span class="grow muted small">{[c.job != null ? `${usd(c.job)} per job` : '', c.day != null ? `${usd(c.day_used)} of ${usd(c.day)} today` : ''].filter(Boolean).join(' · ')}</span></div>
          {/each}
          {#each r.budgets?.jobs ?? [] as j}
            <div class="line row"><span class="grow">{j.title}</span><span class="small" class:warn={!!j.paused}>{usd(j.used)} of {usd(j.limit)}{j.paused ? ` · ${j.paused}` : ''}</span></div>
          {/each}
          {#each r.budgets?.paused ?? [] as p}
            <div class="line row warn"><span class="grow">{p.name}: {p.text}</span></div>
          {/each}
        </section>
      {/if}

      {#if r.compare.cli_usd > 0}
        <section class="card">
          <h3>Compared with the bare Claude CLI{since}</h3>
          <div class="bar"><div class="row"><span class="grow">Bare Claude CLI (estimated)</span><span class="muted small">{usd(r.compare.cli_usd)} at API prices</span></div><i class="fill cli" style="width:100%"></i></div>
          <div class="bar"><div class="row"><span class="grow">awak</span><span class="muted small">{usd(r.compare.awak_usd)} at API prices</span></div><i class="fill" style="width:{Math.max(1, (100 * r.compare.awak_usd) / r.compare.cli_usd)}%"></i></div>
          <p class="muted small">{Math.round(100 * (1 - r.compare.awak_usd / r.compare.cli_usd))}% less for the same work, at API prices: what awak used, plus a Claude turn for every check it did without AI.</p>
        </section>
      {/if}

      <section class="card">
        <div class="row"><h3 class="grow">Saved by awak</h3><button class="small ghost" onclick={refresh}>Refresh</button></div>
        <p class="muted small">Each check awak did itself, without AI, instead of waking Claude. A bare Claude CLI session would spend a turn on each, reading the whole chat again. Counted at the chat's size, read from the cache, plus a short answer: an estimate on the low side.</p>
        {#if r.saved.kinds.length === 0}
          <p class="muted small">Nothing yet: watches, Teams activity and reviews waiting for fixes count here once they run.</p>
        {/if}
        {#each r.saved.kinds as k}
          <div class="line row"><span class="grow">{k.label}</span><span class="muted small">{k.checks} checks</span><span class="num">{kTokens(k.tokens)}</span><span class="num">{usd(k.usd)}</span></div>
        {/each}
      </section>

      {#if r.saved.estimates.some((e) => e.usd > 0)}
        <section class="card">
          <h3>Other savings (estimates)</h3>
          <p class="muted small">Search tool: files the hits came from, read whole (each up to what Claude's Read takes at once), minus what the search returned. Compaction: tokens it removed, read again on every later turn. Cheaper model: jobs priced on their crew member's model. Not in the comparison above.</p>
          {#each r.saved.estimates as e}
            <div class="line row"><span class="grow">{e.label}</span><span class="muted small">{e.checks ? `${e.checks} searches` : ''}</span><span class="num">{e.tokens ? kTokens(e.tokens) : '—'}</span><span class="num">{usd(e.usd)}</span></div>
          {/each}
        </section>
      {/if}

      <section class="card">
        <h3>Used</h3>
        <p class="muted small">{kTokens(r.used.tokens_in)} in · {kTokens(r.used.tokens_out)} out · {kTokens(r.used.tokens_cached)} read from cache. awak runs Claude on your plan; the dollars show what the same tokens would cost through the API, to compare.</p>
        {#each r.crew as c}
          <div class="line row"><span class="grow">{c.name}{c.active ? '' : ' (let go)'}</span><span class="num">{kTokens(c.tokens)}</span><span class="num">{usd(c.usd)}</span></div>
        {/each}
      </section>

      {#if r.accounts?.length}
        <section class="card">
          <h3>Accounts</h3>
          <p class="muted small">{r.accounts_since ? `Tokens and their API price per account since ${new Date(r.accounts_since).toLocaleDateString([], { day: 'numeric', month: 'short' })}, counted on the account that ran each turn` : 'Counted per account from the next turn on'}; then its 5-hour and weekly windows now.</p>
          {#each r.accounts as a (a.id)}
            <div class="line row"><span class="grow">{a.name}</span><span class="muted small">{#if (a.agent ?? 'claude') !== 'claude' && a.has_short === false}{a.long ?? 'week'} {Math.round(a.week * 100)}%{:else}{a.short ?? '5 h'} {Math.round(a.five_hour * 100)}%{a.cap < 1 ? ` (cap ${Math.round(a.cap * 100)}%)` : ''} · {a.long ?? 'week'} {Math.round(a.week * 100)}%{/if}</span><span class="num">{kTokens(a.tokens)}</span><span class="num">{usd(a.usd)}</span></div>
          {/each}
        </section>
      {/if}

      {#if r.agents && r.agents.agents.length > 1}
        <section class="card compare">
          <h3>Agents compared</h3>
          <p class="muted small">Half of the jobs cost less, half more (the median). Dollars are the tokens at each maker's API prices, as each agent counts tokens its own way. Green: the lowest. What a plan does counts only work in awak, so use the account elsewhere and it shows too low.</p>
          <div class="scroll"><table>
            <thead><tr><th></th>{#each r.agents.agents as a (a.agent)}<th>{a.name}</th>{/each}</tr></thead>
            <tbody>{#each r.agents.table as t (t.label)}<tr><td class="muted small">{t.label}</td>{#each t.cells as c, i}<td class:best={t.best === i}>{c}</td>{/each}</tr>{/each}</tbody>
          </table></div>
          {#each r.agents.agents as a (a.agent)}
            {#each a.plans as p}
              <div class="line row"><span class="grow">{a.name} · {p.name} <span class="muted small">· a full {p.window} of this plan does about</span></span><span class="num">{usd(p.holds_usd)}</span><span class="num wide">{usd(p.month_usd)} a month</span></div>
            {/each}
          {/each}
          {#if !r.agents.comparable}<p class="muted small">Too early to name a better one: that needs {r.agents.enough_jobs} finished jobs on at least two agents.</p>{/if}
          {#if r.agents.mixed_jobs}<p class="muted small">{r.agents.mixed_jobs} jobs that changed agent are left out.</p>{/if}
          {#if r.agents.unpriced_note}<p class="muted small">{r.agents.unpriced_note}</p>{/if}
        </section>
      {/if}

      {#if r.maps?.length}
        <section class="card">
          <h3>Project map</h3>
          <p class="muted small">Input tokens of an average turn (new and read from cache) in each repository's chats, before awak first mapped it and since. All time.</p>
          {#each r.maps as m (m.root)}
            <div class="line row"><span class="grow" title={m.root}>{m.name} <span class="muted small">· mapped {short(m.built)} · {m.before.turns} turns before, {m.after.turns} since</span></span><span class="num">{kTokens(m.before.input_per_turn)} → {kTokens(m.after.input_per_turn)}</span><span class="num">{m.change_pct == null ? '—' : `${m.change_pct > 0 ? '+' : ''}${m.change_pct}%`}</span></div>
          {/each}
        </section>
      {/if}

      {#if r.jobs.length}
        <section class="card">
          <h3>Recent jobs</h3>
          <p class="muted small">The costliest first{r.range ? ': jobs last updated in these days, with all they used' : ''}.</p>
          {#each r.jobs as j}
            <div class="line row"><span class="grow">{j.title} <span class="muted small">· {j.crew}</span></span><span class="num">{kTokens(j.tokens)}</span><span class="num">{usd(j.usd)}</span></div>
          {/each}
        </section>
      {/if}
    {/if}
  </div>
</div>

<style>
  .scroll {
    overflow-x: auto;
  }
  .compare table {
    width: 100%;
    border-collapse: collapse;
  }
  .compare th,
  .compare td {
    text-align: left;
    padding: 4px 8px 4px 0;
  }
  .best {
    color: var(--green);
    font-weight: 600;
  }
  .wide {
    min-width: 110px;
  }
  .outlook .who {
    min-width: 140px;
  }
  .warn {
    color: var(--orange);
  }
  .dates {
    gap: 4px;
  }
  .dates input {
    width: auto;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .totals {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: 10px;
  }
  .total {
    gap: 2px;
  }
  .big {
    font-size: 26px;
  }
  .saved .big {
    color: var(--orange);
  }
  .small {
    font-size: var(--fs-sm);
  }
  .line {
    border-top: 1px solid var(--border);
    padding-top: 6px;
    gap: 12px;
    align-items: baseline;
  }
  .bar {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .fill {
    display: block;
    height: 12px;
    border-radius: var(--r-sm);
    background: var(--orange);
  }
  .fill.cli {
    background: var(--muted);
  }
  .num {
    min-width: 56px;
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
</style>
