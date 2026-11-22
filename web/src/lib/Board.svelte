<script lang="ts">
  import { crewById, s, type Column, type Job } from './store.svelte'
  import JobCard from './JobCard.svelte'

  /** One crew member's board, or everyone's (team board) when empty. */
  let { crew = '' }: { crew?: string } = $props()
  let filter = $state('')

  const cols: [Column, string][] = [
    ['backlog', 'Backlog'],
    ['doing', 'Doing'],
    ['done', 'Done'],
  ]
  const who = $derived(crew || filter)
  const jobs = $derived(s.jobs.filter((j) => !who || j.crew === who))
  const inCol = (c: Column): Job[] => {
    // Old files may still hold "review": that is finished too.
    const list = jobs.filter((j) => j.column === c || (c === 'done' && j.column === 'review'))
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
      <div class="head {c}">{label} <span class="muted">{list.length}</span></div>
      {#each c === 'done' ? list.slice(0, 30) : list as j (j.id)}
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
