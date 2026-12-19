<script lang="ts">
  // A file attached to a message (a path in the uploads folder): a thumbnail
  // for an image, a chip otherwise. Fetched with POST, as all signed-in data
  // is (a CDN in front may cache any GET).
  import { onDestroy } from 'svelte'

  let { path }: { path: string } = $props()
  const file = $derived(path.split(/[\\/]/).pop() ?? '')
  const name = $derived(file.replace(/^[0-9a-f]{8}-/, ''))
  const image = $derived(/\.(png|jpe?g|gif|webp|bmp)$/i.test(file))
  let url = $state<string | null>(null)
  let missing = $state(false)

  async function load(): Promise<string | null> {
    if (url) return url
    const r = await fetch('/api/uploads/file', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ name: file }),
    })
    if (!r.ok) {
      missing = true
      return null
    }
    url = URL.createObjectURL(await r.blob())
    return url
  }

  $effect(() => {
    if (image) load()
  })
  onDestroy(() => {
    if (url) URL.revokeObjectURL(url)
  })

  async function open() {
    const u = await load()
    if (u) window.open(u, '_blank', 'noopener')
  }
</script>

<button class="att" class:img={image && url} title={missing ? `${name} (no longer on the server)` : name} onclick={open} disabled={missing}>
  {#if image && url}
    <img src={url} alt={name} />
    <span class="name">{name}</span>
  {:else}
    <span>📎 {name}</span>
  {/if}
</button>

<style>
  .att {
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    max-width: 240px;
    padding: 6px 8px;
    font-size: 13px;
  }
  .att img {
    max-height: 120px;
    max-width: 220px;
    border-radius: var(--r-sm);
    object-fit: contain;
  }
  .att .name,
  .att span {
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .att .name {
    color: var(--muted);
    font-size: var(--fs-xs);
  }
</style>
