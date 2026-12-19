<script lang="ts">
  import { tick } from 'svelte'
  import { confirming } from './store.svelte'

  // One dialog for every confirmation (confirmAsk in store.svelte.ts):
  // a native modal, buttons that name the action, Esc cancels, and focus
  // goes back where it was.
  let dlg = $state<HTMLDialogElement | null>(null)
  let safe = $state<HTMLButtonElement | null>(null)
  let ok = $state<HTMLButtonElement | null>(null)
  let back: HTMLElement | null = null
  const ask = $derived(confirming.ask)

  $effect(() => {
    if (ask && dlg && !dlg.open) {
      back = document.activeElement as HTMLElement | null
      dlg.showModal()
      tick().then(() => (ask.danger ? safe : ok)?.focus())
    } else if (!ask && dlg?.open) dlg.close()
  })

  function answer(v: boolean) {
    confirming.ask?.done(v)
    dlg?.close()
    back?.focus?.()
    back = null
  }
</script>

<dialog
  class="confirm"
  bind:this={dlg}
  aria-labelledby="confirm-title"
  aria-describedby={ask?.body ? 'confirm-body' : undefined}
  oncancel={(e) => {
    e.preventDefault()
    answer(false)
  }}
  onclick={(e) => {
    // A click on the backdrop (outside the box) cancels.
    const r = dlg?.getBoundingClientRect()
    if (e.target === dlg && r && (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)) answer(false)
  }}
>
  {#if ask}
    <h2 id="confirm-title">{ask.title}</h2>
    {#if ask.body}<p id="confirm-body">{ask.body}</p>{/if}
    <div class="btns">
      <button bind:this={safe} onclick={() => answer(false)}>{ask.cancel ?? 'Cancel'}</button>
      <button bind:this={ok} class={ask.danger ? 'danger' : 'primary'} onclick={() => answer(true)}>{ask.confirm}</button>
    </div>
  {/if}
</dialog>

<style>
  .confirm {
    width: min(460px, calc(100vw - 32px));
    background: var(--panel);
    color: inherit;
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    padding: 18px;
    box-shadow: 0 12px 40px var(--shadow-pop);
  }
  .confirm::backdrop {
    background: rgb(0 0 0 / 0.55);
  }
  h2 {
    font-size: var(--fs-lg);
    margin: 0 0 8px;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0 0 16px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .btns {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    flex-wrap: wrap;
  }
</style>
