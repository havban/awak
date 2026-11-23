<script lang="ts">
  import { crewById, DONE_RANGES, inDoneRange, s, setDoneRange, type Column, type DoneRange, type Job } from './store.svelte'
  import JobCard from './JobCard.svelte'

  /** One crew member's board, or everyone's (team board) when empty. */
  let { crew = '' }: { crew?: string } = $props()
  let filter = $state('')
  /** Search in Done: every word in the title, instructions, result or feedback; any date. */
  let q = $state('')
  const matches = (j: Job) => {
    const hay = [j.title, j.prompt, j.result, ...(j.feedback ?? [])].join('\n').toLowerCase()
    return q.toLowerCase().split(/\s+/).filter(Boolean).every((w) => hay.includes(w))
  }

  const cols: [Column, string][] = [
    ['backlog', 'Backlog'],
    ['doing', 'Doing'],
    ['done', 'Done'],
  ]
  const who = $derived(crew || filter)
  const jobs = $derived(s.jobs.filter((j) => !who || j.crew === who))
  const inCol = (c: Column): Job[] => {
    // Old files may still hold "review": that is finished too.
    const list = jobs
      .filter((j) => j.column === c || (c === 'done' && j.column === 'review'))
      .filter((j) => c !== 'done' || (q.trim() ? matches(j) : inDoneRange(j.finished_at)))
    // Newest finished work first; queues in order.
    return c === 'done' || c === 'review' ? list.slice().reverse() : list
  }
</script>

{#if !crew}
  <div class="row filter">
    <button class="small" class:on={!filter} onclick={() => (filter = '')}>Everyone</button>
    {#each s.crews.filter((c) => !c.archived_at || s.jobs.some((j) => j.crew === c.id)) as c}
      <button class="small" class:on={filter === c.id} onclick={() => (filter = c.id)}>{c.name}</button>
    {/each}
  </div>
{/if}
<div class="board">
  {#each cols as [c, label]}
    {@const list = inCol(c)}
    <div class="col">
      <div class="head {c}">
        {label} <span class="muted">{list.length}</span>
        {#if c === 'done'}
          <!-- Keeps a long history readable. -->
          <select class="range" value={s.doneRange} onchange={(e) => setDoneRange((e.target as HTMLSelectElement).value as DoneRange)} aria-label="Show finished jobs from">
            {#each DONE_RANGES as [v, l]}<option value={v}>{l}</option>{/each}
          </select>
        {/if}
      </div>
      {#if c === 'done'}<input class="search" type="search" bind:value={q} placeholder="Search done jobs (any date)…" aria-label="Search done jobs" />{/if}
      {#each c === 'done' ? list.slice(0, q.trim() ? 100 : 30) : list as j (j.id)}
        <JobCard job={j} showCrew={!crew ? (crewById(j.crew)?.name ?? '') : ''} />
      {:else}
        <p class="muted none">Nothing here.</p>
      {/each}
    </div>
  {/each}
</div>

<style>
  .filter {
    margin-bottom: 4px;
  }
  .filter .on {
    border-color: var(--accent);
    color: var(--accent);
  }
  .board {
    display: grid;
    grid-template-columns: repeat(3, minmax(220px, 1fr));
    gap: 10px;
    overflow-x: auto;
    -webkit-overflow-scrolling: touch;
    padding-bottom: 8px;
  }
  .col {
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 220px;
  }
  .head {
    font-weight: 600;
    font-size: 13px;
    padding: 2px 4px;
  }
  .head.doing {
    color: var(--blue);
  }
  .head.done {
    color: var(--green);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .search {
    width: 100%;
    margin-bottom: 8px;
    font-size: 13px;
  }
  .range {
    margin-left: auto;
    font-size: 12px;
    padding: 2px 6px;
    min-height: 0;
  }
  .none {
    font-size: 12.5px;
    margin: 4px;
  }
  /* iPad mini portrait and phones: one swipeable column at a time. */
  @media (max-width: 1000px) {
    .board {
      grid-template-columns: none;
      grid-auto-flow: column;
      grid-auto-columns: min(320px, 82%);
      scroll-snap-type: x mandatory;
    }
    .col {
      scroll-snap-align: start;
    }
  }
</style>
