<script lang="ts">
  import { api, go, run, s, toast, type Repeat } from './store.svelte'

  // Repetitive work awak noticed (learn.rs): learn it (one agent turn, its
  // cost shown first), or dismiss it. On the Playbooks tab and the Team board.
  let { onreview }: { onreview?: (id: string) => void } = $props()
  let asking = $state<Record<string, { tokens: number; usd: number } | null>>({})

  const k = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1000 ? `${Math.floor(n / 1000)}k` : `${n}`)

  async function ask(r: Repeat) {
    asking[r.key] = null
    const c = await run(api<{ tokens: number; usd: number }>('POST', `/api/playbooks/suggestions/${r.key}/cost`))
    if (c) asking[r.key] = c
    else delete asking[r.key]
  }
  async function learn(r: Repeat) {
    delete asking[r.key]
    const w = await run(api<{ workspace: string }>('POST', `/api/playbooks/suggestions/${r.key}/learn`))
    if (w) {
      toast({ ws: w.workspace, title: 'Learning it', body: 'The chat drafts a playbook, scripts and a skill; the draft shows under Knowledge → Playbooks for you to review.' })
      go({ k: 'ws', id: w.workspace })
    }
  }
  const dismiss = (r: Repeat) => run(api('POST', `/api/playbooks/suggestions/${r.key}/dismiss`))
  function review(id: string) {
    if (onreview) onreview(id)
    else {
      sessionStorage.setItem('awak-review-draft', id)
      go({ k: 'playbooks' })
    }
  }
</script>

{#each s.repeats as r (r.key)}
  <section class="card repeat">
    <div class="row"><strong class="tag grow">↻ Repetitive work</strong><span class="muted small">{r.times} times · {r.finished} finished</span></div>
    <p>{r.text}</p>
    <div class="row">
      {#if r.draft}
        <button class="small primary" onclick={() => review(r.draft!)}>Review the draft</button>
      {:else if r.learning}
        <span class="muted small">Learning it in a chat…</span>
        <button class="small ghost" onclick={() => go({ k: 'ws', id: r.learning! })}>Open the chat</button>
      {:else if r.key in asking}
        {#if asking[r.key]}
          <span class="muted small grow cost">One agent turn reads what the finished runs did (about {k(asking[r.key]!.tokens)} tokens of records) and drafts a playbook, scripts and a skill: ≈ ${asking[r.key]!.usd.toFixed(2)} at API prices.</span>
          <button class="small primary" onclick={() => learn(r)}>Learn it</button>
          <button class="small ghost" onclick={() => delete asking[r.key]}>Not now</button>
        {:else}<span class="muted small">Working out the cost…</span>{/if}
      {:else}
        <button class="small primary" onclick={() => ask(r)}>Learn it</button>
        <button class="small ghost" onclick={() => dismiss(r)}>Dismiss</button>
      {/if}
    </div>
  </section>
{/each}

<style>
  .repeat {
    border-color: var(--purple, #b99cff);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .repeat p {
    margin: 0;
  }
  .tag {
    color: var(--purple, #b99cff);
  }
  .cost {
    white-space: normal;
  }
</style>
