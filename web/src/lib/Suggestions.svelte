<script lang="ts">
  // The suggestion list under a box with a Completer.
  import type { Completer } from './completer.svelte'
  let { c, onpick }: { c: Completer; onpick: (item: string) => void } = $props()
</script>

{#if c.sugg.length}
  <ul class="sugg" role="listbox" aria-label="Suggestions">
    {#each c.sugg as item, i}
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <li role="option" aria-selected={i === c.sel} class:on={i === c.sel} onmousedown={(e) => { e.preventDefault(); onpick(item) }}>{item}</li>
    {/each}
    <li class="hint" aria-hidden="true">↑↓ to choose · Tab or Enter to insert · Esc to close</li>
  </ul>
{/if}

<style>
  .sugg {
    list-style: none;
    margin: 0;
    padding: 4px;
    max-height: 30vh;
    overflow-y: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 8px;
    font-family: var(--mono, ui-monospace, monospace);
    font-size: 13px;
  }
  .sugg li {
    padding: 5px 10px;
    border-radius: 6px;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sugg li.on {
    background: var(--accent);
    color: #1a1a1a;
  }
  .sugg li.hint {
    cursor: default;
    opacity: 0.55;
    font-family: inherit;
    font-size: 11.5px;
  }
</style>
