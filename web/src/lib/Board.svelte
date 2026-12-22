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

  const cols: [Column, string, string][] = [
    ['backlog', 'Backlog', 'Nothing in the backlog. Add a job above.'],
    ['doing', 'Doing', 'Nothing doing.'],
    ['done', 'Done', 'Nothing done yet.'],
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
  <div class="row filter" role="group" aria-label="Whose jobs">
    <button class="small seg" aria-pressed={!filter} onclick={() => (filter = '')}>Everyone</button>
    {#each s.crews.filter((c) => !c.archived_at || s.jobs.some((j) => j.crew === c.id)) as c}
      <button class="small seg" aria-pressed={filter === c.id} onclick={() => (filter = c.id)}>{c.name}</button>
    {/each}
  </div>
{/if}
<div class="board">
  {#each cols as [c, label, none]}
    {@const list = inCol(c)}
    <div class="col">
      <div class="head {c}">
        <h2 class="htitle">{label} <span class="muted">{list.length}</span></h2>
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
        <p class="muted none">{c === 'done' && q.trim() ? 'No done job has those words.' : crew || c !== 'backlog' ? none : 'Nothing in the backlog.'}</p>
      {/each}
    </div>
  {/each}
</div>

<style>
  .filter {
    margin-bottom: 4px;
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
    border-radius: var(--r-lg);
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
  .htitle {
    font: inherit;
    margin: 0;
  }
  .search {
    width: 100%;
    margin-bottom: 8px;
    font-size: 13px;
  }
  .range {
    margin-left: auto;
    font-size: var(--fs-xs);
    padding: 2px 6px;
    min-height: 0;
  }
  .none {
    font-size: var(--fs-sm);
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
