<!-- How hard Claude thinks: "" is the default (what `none` says). -->
<script lang="ts">
  let { value = $bindable(''), none = 'Default', label = '', onpick }: { value?: string; none?: string; label?: string; onpick?: (v: string) => void } = $props()
  const LEVELS = [['low', 'Low'], ['medium', 'Medium'], ['high', 'High'], ['xhigh', 'Extra high'], ['max', 'Max']]
</script>

<select bind:value aria-label={label || undefined} onchange={(e) => onpick?.(e.currentTarget.value)}>
  <option value="">{none}</option>
  {#each LEVELS as [v, l] (v)}<option value={v}>{l}</option>{/each}
</select>
