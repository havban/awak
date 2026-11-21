<script lang="ts">
  import type { Crew } from './store.svelte'

  /** A crew member's portrait, or a preview (name, gender, look) for hiring. */
  let {
    crew = null,
    name = '',
    gender = 'female',
    look = 0,
    size = 32,
  }: { crew?: Crew | null; name?: string; gender?: string; look?: number; size?: number } = $props()

  const src = $derived(
    crew
      ? `/api/avatar/${encodeURIComponent(crew.id)}?v=${crew.look ?? 0}`
      : `/api/avatar-preview?name=${encodeURIComponent(name)}&gender=${gender}&look=${look}`,
  )
</script>

<img {src} alt="" width={size} height={size} style="width: {size}px; height: {size}px" loading="lazy" draggable="false" />

<style>
  img {
    border-radius: 50%;
    flex: none;
    display: block;
    background: var(--panel2);
  }
</style>
