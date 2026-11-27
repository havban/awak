<script lang="ts">
  import { s } from './store.svelte'

  /** An account id, "default", "auto", or "" (use the setting). */
  let { value = $bindable(), inherit = false, label = 'Claude account', inheritLabel = 'From settings' }: { value: string; inherit?: boolean; label?: string; inheritLabel?: string } = $props()
  // As the sidebar shows it: a window past its reset is empty again.
  const used = (id: string) => {
    const u = s.usages[id]?.five_hour
    if (!u) return ''
    const pct = u[1] > 0 && u[1] * 1000 <= Date.now() ? 0 : Math.round(u[0] * 100)
    const cap = s.settings?.account_caps?.[id]
    return ` · ${pct}% of 5 h used${cap && cap < 100 ? ` (cap ${cap}%)` : ''}`
  }
</script>

{#if s.accounts.length > 1 || value === 'auto'}
  <label class="field">{label}
    <select bind:value>
      {#if inherit}<option value="">{inheritLabel}</option>{/if}
      <option value="auto">Auto: the one with the most plan left</option>
      {#each s.accounts as a}<option value={a.id}>{a.name}{used(a.id)}</option>{/each}
    </select>
  </label>
{/if}
