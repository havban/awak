<script lang="ts">
  import { onMount } from 'svelte'
  import { api, ago, kTokens, run } from './store.svelte'
  import TopBar from './TopBar.svelte'

  type Sum = { tokens: number; tokens_in: number; tokens_out: number; tokens_cached: number; usd: number }
  type Report = {
    used: Sum
    crew: (Sum & { name: string; active: boolean })[]
    jobs: (Sum & { title: string; crew: string; column: string })[]
    accounts?: { id: string; name: string; turns: number; tokens: number; usd: number; five_hour: number; week: number; cap: number }[]
    accounts_since?: string | null
    compare: { since: string | null; cli_usd: number; awak_usd: number }
    saved: { since: string | null; checks: number; tokens: number; usd: number; kinds: { kind: string; label: string; checks: number; tokens: number; usd: number }[]; estimates: { kind: string; label: string; checks?: number; tokens: number; usd: number }[] }
  }

  let r = $state<Report | null>(null)
  async function refresh() {
    r = (await run(api<Report>('POST', '/api/usage'))) ?? null
  }
  onMount(refresh)
  // Dollars and savings are counted from the same day (awak 0.2.59, or the
  // first check); token totals from the first run.
  const since = $derived(r?.compare.since ? ` since ${new Date(r.compare.since).toLocaleDateString(undefined, { day: 'numeric', month: 'short' })}` : '')
  const usd = (n: number) => (n >= 100 ? `$${Math.round(n)}` : `$${n.toFixed(2)}`)
</script>

<TopBar title="Usage" sub="Tokens used, and what awak saved" />
<div class="page">
  <div class="page-body">
    {#if !r}
      <p class="muted">Counting…</p>
    {:else}
      <div class="totals">
        <section class="card total">
          <span class="muted small">Used</span>
          <b class="big">{usd(r.used.usd)}</b>
          <span class="small">at API prices{since} · {kTokens(r.used.tokens)} tokens all time</span>
        </section>
        <section class="card total saved">
          <span class="muted small">Saved by awak</span>
          <b class="big">{usd(r.saved.usd)}</b>
          <span class="small">at API prices{since} · {kTokens(r.saved.tokens)} tokens</span>
        </section>
        <section class="card total">
          <span class="muted small">Checks without AI</span>
          <b class="big">{r.saved.checks}</b>
          <span class="small">Claude turns not needed{r.saved.since ? ` since ${ago(r.saved.since)}` : ''}</span>
        </section>
      </div>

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
            <div class="line row"><span class="grow">{a.name}</span><span class="muted small">5 h {Math.round(a.five_hour * 100)}%{a.cap < 1 ? ` (cap ${Math.round(a.cap * 100)}%)` : ''} · week {Math.round(a.week * 100)}%</span><span class="num">{kTokens(a.tokens)}</span><span class="num">{usd(a.usd)}</span></div>
          {/each}
        </section>
      {/if}

      {#if r.jobs.length}
        <section class="card">
          <h3>Recent jobs</h3>
          {#each r.jobs as j}
            <div class="line row"><span class="grow">{j.title} <span class="muted small">· {j.crew}</span></span><span class="num">{kTokens(j.tokens)}</span><span class="num">{usd(j.usd)}</span></div>
          {/each}
        </section>
      {/if}
    {/if}
  </div>
</div>

<style>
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
    font-size: 12.5px;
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
    border-radius: 4px;
    background: var(--orange);
  }
  .fill.cli {
    background: var(--muted, #8d94a3);
  }
  .num {
    min-width: 56px;
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
</style>
