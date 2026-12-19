<script lang="ts">
  import { dismissToast, openWs, s, type Toast } from './store.svelte'

  /** Phones see two at a time, wider screens three; the rest are counted. */
  let wide = $state(matchMedia('(min-width: 700px)').matches)
  $effect(() => {
    const m = matchMedia('(min-width: 700px)')
    const on = () => (wide = m.matches)
    m.addEventListener('change', on)
    return () => m.removeEventListener('change', on)
  })
  const shown = $derived(s.toasts.slice(0, wide ? 3 : 2))
  const more = $derived(s.toasts.length - shown.length)

  // Swipe sideways to dismiss: the toast follows the finger; past a third
  // of its width (or a quick flick) it flies off. A tap opens it.
  let drag: { id: number; x0: number; t0: number; dx: number; moved: boolean } | null = $state(null)

  function down(e: PointerEvent, t: Toast) {
    drag = { id: t.id, x0: e.clientX, t0: e.timeStamp, dx: 0, moved: false }
    ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
  }
  function move(e: PointerEvent) {
    if (!drag) return
    drag.dx = e.clientX - drag.x0
    if (Math.abs(drag.dx) > 6) drag.moved = true
  }
  function up(e: PointerEvent, t: Toast) {
    if (!drag || drag.id !== t.id) return
    const width = (e.currentTarget as HTMLElement).offsetWidth
    // A flick: quick and far enough to be meant (a nudge springs back).
    const fast = Math.abs(drag.dx) > 60 && Math.abs(drag.dx) / Math.max(1, e.timeStamp - drag.t0) > 0.6
    const { moved, dx } = drag
    drag = null
    if (moved && (Math.abs(dx) > width / 3 || fast)) dismissToast(t.id)
    else if (!moved) {
      dismissToast(t.id)
      if (t.ws) openWs(t.ws)
    }
  }
  const offset = (t: Toast) => (drag && drag.id === t.id ? drag.dx : 0)
</script>

<div class="toasts" aria-live="polite">
  {#each shown as t (t.id)}
    <div
      class="toast"
      class:dragging={drag?.id === t.id}
      role="button"
      tabindex="0"
      style="transform: translateX({offset(t)}px); opacity: {1 - Math.min(Math.abs(offset(t)) / 240, 0.8)}"
      onpointerdown={(e) => down(e, t)}
      onpointermove={move}
      onpointerup={(e) => up(e, t)}
      onpointercancel={() => (drag = null)}
      onkeydown={(e) => {
        if (e.key === 'Enter') { dismissToast(t.id); if (t.ws) openWs(t.ws) }
        if (e.key === 'Escape') dismissToast(t.id)
      }}
    >
      <b>{t.title}</b>
      {#if t.body}<span>{t.body}</span>{/if}
    </div>
  {/each}
  {#if more > 0}
    <button class="more" onclick={() => (s.toasts = [])}>+{more} more · clear</button>
  {/if}
</div>

<style>
  /* At the top, under the title bar (at the bottom they covered the message
     box). Small: one line of title, one of text. */
  .toasts {
    position: fixed;
    right: 10px;
    top: calc(env(safe-area-inset-top) + 58px);
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 6px;
    z-index: 50;
    width: min(340px, calc(100vw - 20px));
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    width: 100%;
    background: var(--panel2);
    border: 1px solid var(--border);
    border-left: 3px solid var(--accent);
    border-radius: 8px;
    padding: 6px 10px;
    display: flex;
    flex-direction: column;
    gap: 1px;
    box-shadow: 0 4px 16px #0007;
    cursor: pointer;
    touch-action: pan-y;
    user-select: none;
    transition: transform 0.18s ease, opacity 0.18s ease;
  }
  .toast.dragging {
    transition: none;
  }
  .toast b,
  .toast span {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .toast b {
    font-size: 13px;
  }
  .toast span {
    color: var(--muted);
    font-size: var(--fs-xs);
  }
  .more {
    pointer-events: auto;
    font-size: var(--fs-xs);
    padding: 2px 10px;
    min-height: 0;
    border-radius: var(--r-lg);
    background: var(--panel2);
    color: var(--muted);
  }
</style>
