<script lang="ts">
  import { ago, api, go, run, wsById, type Job } from './store.svelte'
  import { md } from './format'
  import Avatar from './Avatar.svelte'
  import Perm from './Perm.svelte'
  import { statusLabel } from './store.svelte'
  import { crewById } from './store.svelte'

  let { job, showCrew = '' }: { job: Job; showCrew?: string } = $props()
  let open = $state(false)
  let sendingBack = $state(false)
  let feedback = $state('')
  let busy = $state(false)

  const worker = $derived(wsById(job.worker))
  /** Finished (old files may still say "review"). */
  const finished = $derived(job.column === 'done' || job.column === 'review')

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
  async function remove() {
    const q = job.column === 'doing' ? `Stop the job “${job.title}”? Its sub-agent is stopped and the job is removed.` : `Remove the job “${job.title}”?`
    if (confirm(q)) await run(api('DELETE', `/api/jobs/${job.id}`))
  }
</script>

<div class="job" class:failed={job.failed}>
  <div class="top">
    <!-- Tapping the card shows the longer text; the sub-agent has its own button. -->
      <button class="title" onclick={() => (open = !open)}>
      <span class="t">{job.title}</span>
      <span class="meta">
        {#if showCrew}<span class="who"><Avatar crew={crewById(job.crew)} size={18} />{showCrew}</span>{/if}
        {#if job.failed}<span class="chip bad">failed</span>{/if}
        {#if job.feedback.length}<span class="chip">sent back ×{job.feedback.length}</span>{/if}
        <span class="muted">{ago(job.finished_at ?? job.started_at ?? job.created_at)}</span>
      </span>
      {#if job.column === 'doing' && worker}
        <span class="now {worker.status}">{worker.status === 'waiting' ? statusLabel(worker) : worker.activity || 'working…'}</span>
      {/if}
    </button>
    {#if worker}
      <button class="side" class:primary={worker.status === 'waiting'} onclick={() => go({ k: 'ws', id: worker.id })}
        aria-label={worker.status === 'waiting' ? 'Answer in the sub-agent' : 'Open the sub-agent'}>
        {worker.status === 'waiting' ? 'Answer' : 'Open'} ›
      </button>
    {/if}
  </div>

  <!-- A question or permission request from the sub-agent: answer it right
       here. The job stays in progress meanwhile. -->
  {#if job.column === 'doing' && worker && worker.pending.length}
    {#key worker.pending[0].request_id}
      <Perm ws={worker} req={worker.pending[0]} open={true} />
    {/key}
  {/if}
  <!-- The result shows straight away; the rest on tap. -->
  {#if finished && job.result && !open}
    <button class="title preview" onclick={() => (open = true)}>{job.result.length > 220 ? job.result.slice(0, 220) + '…' : job.result}</button>
  {/if}
  {#if open}
    <div class="body">
      {#if job.prompt && job.prompt !== job.title}<div class="prompt">{job.prompt}</div>{/if}
      {#if job.result}<div class="md result">{@html md(job.result)}</div>{/if}
      {#each job.feedback as f}<div class="fb">↩ {f}</div>{/each}
      {#each job.notes as n}<div class="note muted">{n}</div>{/each}
    </div>
  {/if}

  <div class="actions">
    {#if finished && !crewById(job.crew)?.archived_at}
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
    {#if !sendingBack && !crewById(job.crew)?.archived_at}
      <button class="small ghost danger" onclick={remove}>{job.column === 'doing' ? 'Stop' : 'Remove'}</button>
    {/if}
  </div>
</div>

<style>
  .job {
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .job.failed {
    border-color: #6b2b2b;
  }
  .top {
    display: flex;
    gap: 8px;
    align-items: flex-start;
  }
  .top .title {
    flex: 1;
    min-width: 0;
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
  .title {
    all: unset;
    cursor: pointer;
    display: flex;
    flex-direction: column;
    gap: 4px;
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
</style>
