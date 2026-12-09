<script lang="ts">
  // One plugin field (a page's form, or the plugin's settings), by type:
  // string, secret, number, bool, select.
  let { f, value = $bindable('') }: { f: any; value: string } = $props()
  const kind = $derived(f?.type ?? 'string')
</script>

{#if kind === 'bool'}
  <label class="check"><input type="checkbox" checked={value === 'true'} onchange={(e) => (value = String((e.target as HTMLInputElement).checked))} />{f.label}</label>
{:else}
  <label class="field">
    {f.label}
    {#if kind === 'select'}
      <select bind:value>
        {#each f.options ?? [] as o}<option value={o}>{o}</option>{/each}
      </select>
    {:else}
      <input type={kind === 'secret' ? 'password' : kind === 'number' ? 'number' : 'text'} bind:value placeholder={f.label} autocomplete="off" />
    {/if}
  </label>
{/if}
{#if f.help}<p class="muted small help">{f.help}</p>{/if}

<style>
  .help {
    margin: 2px 0 0;
  }
</style>
