<script lang="ts">
  import { go, s } from './store.svelte'

  // Knowledge's tabs: what agents search, their skills, and playbooks.
  let { on }: { on: 'knowledge' | 'skills' | 'playbooks' } = $props()
  const drafts = $derived(s.skillDrafts.length)
  const learn = $derived(s.playbookDrafts.length + s.repeats.length)
</script>

<nav class="tabs" aria-label="Knowledge">
  <button type="button" aria-current={on === 'knowledge' ? 'page' : undefined} class="tab seg" onclick={() => go({ k: 'knowledge' })}>Search</button>
  <button type="button" aria-current={on === 'skills' ? 'page' : undefined} class="tab seg" class:due={drafts > 0} onclick={() => go({ k: 'skills' })}>Skills{drafts ? ` · ${drafts}` : ''}</button>
  <button type="button" aria-current={on === 'playbooks' ? 'page' : undefined} class="tab seg" class:due={learn > 0} onclick={() => go({ k: 'playbooks' })}>Playbooks{learn ? ` · ${learn}` : ''}</button>
</nav>

<style>
  .tabs {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--border);
    padding-bottom: 8px;
  }
  .tab.due {
    color: var(--orange);
  }
</style>
