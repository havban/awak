<script lang="ts">
  import { go, s } from './store.svelte'

  // Knowledge's two tabs: what agents search, and their skills.
  let { on }: { on: 'knowledge' | 'skills' } = $props()
  const drafts = $derived(s.skillDrafts.length)
</script>

<div class="tabs" role="tablist">
  <button type="button" role="tab" aria-selected={on === 'knowledge'} class="tab" class:on={on === 'knowledge'} onclick={() => go({ k: 'knowledge' })}>Search</button>
  <button type="button" role="tab" aria-selected={on === 'skills'} class="tab" class:on={on === 'skills'} class:due={drafts > 0} onclick={() => go({ k: 'skills' })}>Skills{drafts ? ` · ${drafts}` : ''}</button>
</div>

<style>
  .tabs {
    display: flex;
    gap: 4px;
    border-bottom: 1px solid var(--border);
    padding-bottom: 8px;
  }
  .tab {
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 5px 12px;
    color: var(--fg, inherit);
  }
  .tab.on {
    background: var(--panel2, var(--panel));
    border-color: var(--border);
    font-weight: 600;
  }
  .tab.due {
    color: var(--orange);
  }
</style>
