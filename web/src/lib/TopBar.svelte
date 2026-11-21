<script lang="ts">
  import type { Snippet } from 'svelte'
  import { s } from './store.svelte'

  let { title, sub = '', children }: { title: string; sub?: string; children?: Snippet } = $props()
</script>

<header>
  <button class="ghost menu" onclick={() => (s.nav = true)} title="Show the list" aria-label="Show the list">☰</button>
  <div class="t">
    <h2>{title}</h2>
    {#if sub}<div class="sub">{sub}</div>{/if}
  </div>
  {#if children}<div class="actions">{@render children()}</div>{/if}
</header>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    min-height: 52px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
    flex: none;
  }
  .t {
    flex: 1;
    min-width: 0;
  }
  h2 {
    font-size: 17px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sub {
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .actions {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .menu {
    display: none;
    font-size: 20px;
    padding: 0 8px;
  }
  @media (max-width: 900px) {
    .menu {
      display: block;
    }
  }
</style>
