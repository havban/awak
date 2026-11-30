<script lang="ts">
  import { api, run, s, type Reply } from './store.svelte'
  import TopBar from './TopBar.svelte'

  // Auto replies to mentions in Slack and Teams: the switch, the ones
  // waiting for approval (editable), and what was sent.
  const waiting = $derived(s.replies.filter((r) => r.state === 'pending' || r.state === 'failed').slice().reverse())
  const done = $derived(s.replies.filter((r) => r.state === 'sent' || r.state === 'sending' || r.state === 'discarded').slice().reverse().slice(0, 200))
  const on = $derived(!!s.settings?.auto_reply)
  let edits = $state<Record<string, string>>({})

  const when = (t: string) => new Date(t).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })
  const place = (r: Reply) => [r.app, r.place, r.kind === 'dm' ? 'direct message' : ''].filter(Boolean).join(' · ')

  async function toggle() {
    if (!s.settings) return
    const next = !s.settings.auto_reply
    const r = await run(api<any>('PUT', '/api/settings', { ...s.settings, auto_reply: next }))
    if (r !== undefined) s.settings = { ...s.settings, auto_reply: next }
  }
  async function send(r: Reply) {
    await run(api('POST', `/api/replies/${r.id}/send`, { text: edits[r.id] ?? null }))
    delete edits[r.id]
  }
  const discard = (r: Reply) => run(api('POST', `/api/replies/${r.id}/discard`, {}))
</script>

<TopBar title="Replies" />
<div class="page">
<div class="page-body">
  <div class="row">
    <p class="muted grow">Every {Math.max(5, s.settings?.review_inbox_minutes ?? 5)} minutes awak looks in Slack and Teams for messages that mention you. A direct message, or a thread you wrote in before, is answered right away; others wait here for you. Each reply says Claude posted it.</p>
    <button class="switch" class:on onclick={toggle}><i></i>{on ? 'Auto reply on' : 'Auto reply off'}</button>
  </div>

  <h3>Waiting for you ({waiting.length})</h3>
  {#each waiting as r (r.id)}
    <div class="card asks">
      <div class="head"><b>{r.from || 'Someone'}</b><span class="muted">{place(r)}</span><span class="grow"></span><span class="muted">{when(r.at)}</span><a href={r.link} target="_blank" rel="noreferrer">Open</a></div>
      {#if r.message}<div class="msg">“{r.message}”</div>{/if}
      {#if r.error}<div class="err">Not sent: {r.error}</div>{/if}
      <textarea rows="3" value={edits[r.id] ?? r.text} oninput={(e) => (edits[r.id] = (e.target as HTMLTextAreaElement).value)}></textarea>
      <div class="row"><button class="primary small" onclick={() => send(r)}>Send</button><button class="small" onclick={() => discard(r)}>Discard</button></div>
    </div>
  {:else}
    <p class="muted">Nothing to approve.</p>
  {/each}

  <h3>Sent ({done.length})</h3>
  {#each done as r (r.id)}
    <div class="card">
      <div class="head"><b>{r.from || 'Someone'}</b><span class="muted">{place(r)}</span><span class="grow"></span><span class="muted">{when(r.at)}</span><a href={r.link} target="_blank" rel="noreferrer">Open</a></div>
      {#if r.message}<div class="msg">“{r.message}”</div>{/if}
      <div class="text">{r.text}</div>
      <div class="state" class:ok={r.state === 'sent'}>{r.state === 'sending' ? 'sending…' : r.state === 'discarded' ? 'discarded' : r.auto ? 'sent by itself' : 'sent, approved'}</div>
    </div>
  {:else}
    <p class="muted">Nothing sent yet.</p>
  {/each}
</div>
</div>

<style>
  h3 { margin: 8px 0 0; }
  .row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .grow { flex: 1; }
  .card { border: 1px solid var(--border); border-radius: 8px; padding: 10px 12px; background: var(--panel); display: flex; flex-direction: column; gap: 6px; }
  .card.asks { border-color: var(--orange, #e8a15c); }
  .head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .msg { color: var(--muted); font-size: 13px; }
  .text { white-space: pre-wrap; }
  .state { font-size: 12px; color: var(--muted); }
  .state.ok { color: var(--green); }
  .err { color: var(--red, #e06c6c); font-size: 13px; }
  textarea { width: 100%; box-sizing: border-box; }
  .switch i { display: inline-block; width: 8px; height: 8px; border-radius: 50%; background: var(--muted); margin-right: 6px; }
  .switch.on i { background: var(--green); }
</style>
