<script lang="ts">
  import { s, windowTags } from './store.svelte'

  /** An account id, "default", "auto", or "" (use the setting). */
  let { value = $bindable(), inherit = false, label = 'Claude account', inheritLabel = 'From settings' }: { value: string; inherit?: boolean; label?: string; inheritLabel?: string } = $props()
  // As the sidebar shows it: a window past its reset is empty again.
  const used = (id: string) => {
    const [short, long] = windowTags(id)
    // Its short window, or its only one (Codex's Free plan: 30 days).
    const w = s.usages[id]?.five_hour ?? s.usages[id]?.seven_day
    if (!w) return ''
    const pct = w[1] > 0 && w[1] * 1000 <= Date.now() ? 0 : Math.round(w[0] * 100)
    const cap = s.settings?.account_caps?.[id]
    return ` · ${pct}% of ${s.usages[id]?.five_hour ? short : long} used${cap && cap < 100 ? ` (cap ${cap}%)` : ''}`
  }
  const codex = $derived(s.accounts.some((a) => a.agent === 'codex'))
</script>

{#if s.accounts.length > 1 || value === 'auto'}
  <label class="field">{label}
    <select bind:value>
      {#if inherit}<option value="">{inheritLabel}</option>{/if}
      <option value="auto">Auto: the one with the most plan left</option>
      {#each s.accounts as a}<option value={a.id}>{a.name}{codex ? ` (${a.agent === 'codex' ? 'Codex' : 'Claude'})` : ''}{used(a.id)}</option>{/each}
    </select>
  </label>
{/if}
