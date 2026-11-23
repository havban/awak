<script lang="ts">
  import { s } from './store.svelte'

  /** An account id, "default", "auto", or "" (use the setting). */
  let { value = $bindable(), inherit = false, label = 'Claude account', inheritLabel = 'From settings' }: { value: string; inherit?: boolean; label?: string; inheritLabel?: string } = $props()
  const used = (id: string) => {
    const u = s.usages[id]?.five_hour
    return u ? ` · ${Math.round(u[0] * 100)}% of 5 h used` : ''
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
