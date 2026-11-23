<script lang="ts">
  import { tick } from 'svelte'
  import { api, s, toast, type Ws } from './store.svelte'
  import { md, toolSummary } from './format'
  import Header from './Header.svelte'
  import Perm from './Perm.svelte'
  import { attachable, pickFiles } from './attach'

  let { ws, header = true, readonly = false }: { ws: Ws; header?: boolean; readonly?: boolean } = $props()

  let text = $state('')
  let sending = $state(false)
  let scroller: HTMLElement | undefined = $state()
  let stick = true

  type Item =
    | { k: 'user'; text: string; from?: string | null }
    | { k: 'text'; text: string }
    | { k: 'thinking'; text: string }
    | { k: 'tool'; block: any; result?: any }
    | { k: 'perm'; req: any; decision?: string }
    | { k: 'result'; ev: any }
    | { k: 'sys'; text: string; err?: boolean }

  const items = $derived.by(() => {
    const evs = s.events[ws.id] ?? []
    const out: Item[] = []
    const tools = new Map<string, Item & { k: 'tool' }>()
    const perms = new Map<string, Item & { k: 'perm' }>()
    for (const ev of evs) {
      switch (ev.type) {
        case 'awak_user':
          out.push({ k: 'user', text: ev.from ? ev.text.replace(`[from ${ev.from}] `, '') : ev.text, from: ev.from })
          break
        case 'assistant':
          for (const b of ev.message?.content ?? []) {
            if (b.type === 'text' && b.text?.trim()) out.push({ k: 'text', text: b.text })
            else if (b.type === 'thinking' && b.thinking?.trim()) out.push({ k: 'thinking', text: b.thinking })
            else if (b.type === 'tool_use') {
              const it = { k: 'tool' as const, block: b }
              tools.set(b.id, it)
              out.push(it)
            }
          }
          break
        case 'user':
          for (const b of Array.isArray(ev.message?.content) ? ev.message.content : []) {
            const t = b.type === 'tool_result' && tools.get(b.tool_use_id)
            if (t) t.result = b
          }
          break
        case 'awak_perm': {
          const it = { k: 'perm' as const, req: ev.request }
          perms.set(ev.request.request_id, it)
          out.push(it)
          break
        }
        case 'awak_perm_answer': {
          const p = perms.get(ev.request_id)
          if (p) p.decision = ev.decision
          break
        }
        case 'result':
          out.push({ k: 'result', ev })
          break
        case 'awak_init':
          out.push({ k: 'sys', text: `Claude started${ev.model ? ' · ' + ev.model : ''}` })
          break
        case 'awak_exit':
          out.push({ k: 'sys', text: ev.ok ? 'Claude stopped' : 'Claude exited with an error', err: !ev.ok })
          break
        case 'awak_stderr':
          out.push({ k: 'sys', text: ev.text, err: true })
          break
        case 'awak_clear':
          out.push({ k: 'sys', text: '— new conversation —' })
          break
      }
    }
    return out
  })

  const draft = $derived(s.drafts[ws.id] ?? '')
  const pendingIds = $derived(new Set(ws.pending.map((p) => p.request_id)))

  function onScroll() {
    if (!scroller) return
    stick = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 80
  }

  $effect(() => {
    items.length
    draft
    if (stick) tick().then(() => scroller && (scroller.scrollTop = scroller.scrollHeight))
  })

  async function send(e?: Event) {
    e?.preventDefault()
    const t = text.trim()
    if (!t || sending) return
    sending = true
    try {
      await api('POST', `/api/workspaces/${ws.id}/send`, { text: t })
      text = ''
      stick = true
    } catch (err: any) {
      toast({ ws: null, title: 'Not sent', body: err.message })
    } finally {
      sending = false
    }
  }

  /** Enter sends (also on the iPad); Shift+Enter starts a new line. Not while
   * an input method (Japanese, Chinese…) is composing: its Enter picks a word. */
  function onKey(e: KeyboardEvent) {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) send(e)
    // Tab goes to Send. Safari (iPad, Mac) leaves buttons out of the Tab
    // order unless a setting is on, so move the focus explicitly.
    else if (e.key === 'Tab' && !e.shiftKey && !e.altKey && !e.metaKey && !e.ctrlKey) {
      e.preventDefault()
      sendBtn?.focus()
    }
  }
  let sendBtn: HTMLButtonElement | undefined = $state()
  let box: HTMLTextAreaElement | undefined = $state()

  let copied = $state(-1)
  /** Copies a reply as Markdown (the clipboard API needs HTTPS; fall back). */
  async function copy(text: string, i: number) {
    try {
      await navigator.clipboard.writeText(text)
    } catch {
      const ta = document.createElement('textarea')
      ta.value = text
      document.body.appendChild(ta)
      ta.select()
      document.execCommand('copy')
      ta.remove()
    }
    copied = i
    setTimeout(() => (copied = copied === i ? -1 : copied), 1500)
  }

  function ago(ms: number | null | undefined) {
    if (!ms) return ''
    const s = Math.round(ms / 1000)
    return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`
  }
</script>

{#if header}<Header {ws} />{/if}

<div class="log" bind:this={scroller} onscroll={onScroll}>
  {#each items as it, i (i)}
    {#if it.k === 'user'}
      <div class="user">
        {#if it.from}<div class="from">from {it.from}</div>{/if}
        <div class="bubble">{it.text}</div>
      </div>
    {:else if it.k === 'text'}
      <div class="reply">
        <div class="md">{@html md(it.text)}</div>
        <button class="copy small ghost" onclick={() => copy(it.text, i)}>{copied === i ? 'Copied' : 'Copy'}</button>
      </div>
    {:else if it.k === 'thinking'}
      <details class="thinking"><summary>thinking</summary><pre>{it.text}</pre></details>
    {:else if it.k === 'tool'}
      {@const sum = toolSummary(it.block)}
      <details class="tool" class:err={it.result?.is_error}>
        <summary>
          <span class="tname">{it.block.name}</span>
          <span class="targ">{sum}</span>
          {#if !it.result}<span class="spin"></span>{/if}
        </summary>
        {#if it.block.name === 'Edit' && it.block.input?.old_string !== undefined}
          <pre class="diff"><span class="del">{it.block.input.old_string}</span><span class="add">{it.block.input.new_string}</span></pre>
        {:else if it.block.name === 'Write'}
          <pre>{it.block.input?.content}</pre>
        {:else if it.block.name !== 'Bash' && it.block.name !== 'Read'}
          <pre>{JSON.stringify(it.block.input, null, 2)}</pre>
        {/if}
        {#if it.result}
          <pre class="out">{typeof it.result.content === 'string'
              ? it.result.content
              : (it.result.content ?? []).map((c: any) => c.text ?? '').join('\n')}</pre>
        {/if}
      </details>
    {:else if it.k === 'perm'}
      <Perm {ws} req={it.req} open={pendingIds.has(it.req.request_id)} decision={it.decision} />
    {:else if it.k === 'result'}
      <div class="result" class:err={it.ev.is_error}>
        {it.ev.is_error
          ? `stopped (${it.ev.subtype})`
          : it.ev.subtype === 'interim'
            ? `still working: waiting for ${it.ev.background ?? 1} background task${(it.ev.background ?? 1) === 1 ? '' : 's'}`
            : 'done'}
        {#if it.ev.duration_ms}· {ago(it.ev.duration_ms)}{/if}
      </div>
    {:else if it.k === 'sys'}
      <div class="sys" class:err={it.err}>{it.text}</div>
    {/if}
  {/each}
  {#if draft}
    <div class="md streaming">{@html md(draft)}</div>
  {/if}
  {#if ws.status === 'working'}
    <div class="working"><span class="spin"></span> {ws.activity || 'Working…'}</div>
  {/if}
  {#if items.length === 0 && !draft}
    <div class="sys">Send a message to start Claude in <code>{ws.cwd}</code>.</div>
  {/if}
</div>

{#if !readonly}
<!-- Not a <form>, and marked as no-autofill: Chrome on iPad shows its
     AutoFill bar (passwords, cards, addresses) over form fields, covering
     the message box. -->
<div class="composer" role="group" aria-label="Message">
  <button type="button" class="ghost attach" onclick={() => pickFiles(box)} title="Attach files (or paste / drop them in the message)" aria-label="Attach files">📎</button>
  <textarea
    bind:value={text}
    bind:this={box}
    use:attachable
    onkeydown={onKey}
    enterkeyhint="send"
    name="awak-message"
    autocomplete="off"
    aria-autocomplete="none"
    data-form-type="other"
    data-lpignore="true"
    data-1p-ignore
    rows="2"
    placeholder={ws.status === 'working' ? 'Queue a message…' : `Message ${ws.name}…`}
  ></textarea>
  <!-- Not `disabled`: a disabled button cannot take focus, so Tab could not
       reach it; an empty message is ignored instead. -->
  <button type="button" class="primary" bind:this={sendBtn} onclick={send} aria-disabled={!text.trim() || sending} class:dim={!text.trim() || sending}>Send</button>
</div>
{/if}

<style>
  .log {
    flex: 1;
    overflow-y: auto;
    padding: 16px max(16px, calc((100% - 860px) / 2));
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .user {
    align-self: flex-end;
    max-width: 85%;
  }
  .from {
    font-size: 11px;
    color: var(--purple);
    text-align: right;
    margin-bottom: 2px;
  }
  .bubble {
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 12px 12px 2px 12px;
    padding: 8px 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .md {
    overflow-wrap: anywhere;
    line-height: 1.55;
  }
  .md :global(pre) {
    background: var(--panel);
    padding: 10px;
    border-radius: 6px;
    overflow-x: auto;
  }
  .md :global(p) {
    margin: 0.4em 0;
  }
  .md :global(table) {
    border-collapse: collapse;
  }
  .md :global(td),
  .md :global(th) {
    border: 1px solid var(--border);
    padding: 3px 8px;
  }
  .reply {
    position: relative;
  }
  .copy {
    float: right;
    margin: -4px 0 0 8px;
    color: var(--muted);
    min-height: 0;
    padding: 2px 8px;
    font-size: 12px;
  }
  .streaming {
    opacity: 0.85;
  }
  details {
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--panel);
    font-size: 13px;
  }
  details.err {
    border-color: #6b2b2b;
  }
  summary {
    padding: 6px 10px;
    cursor: pointer;
    display: flex;
    gap: 8px;
    align-items: center;
    overflow: hidden;
  }
  .tname {
    color: var(--accent);
    font-weight: 600;
    flex: none;
  }
  .targ {
    color: var(--muted);
    font-family: var(--mono);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  details pre {
    margin: 0;
    padding: 8px 10px;
    border-top: 1px solid var(--border);
    max-height: 360px;
    overflow: auto;
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .diff span {
    display: block;
  }
  .del {
    background: #3a1d1d;
    color: #f2b8b8;
  }
  .add {
    background: #1b3322;
    color: #b8f2c6;
  }
  .out {
    color: var(--muted);
  }
  .thinking summary {
    color: var(--muted);
    font-style: italic;
  }
  .result,
  .sys {
    font-size: 12px;
    color: var(--muted);
    text-align: center;
    white-space: pre-wrap;
  }
  .result.err,
  .sys.err {
    color: var(--red);
  }
  .working {
    color: var(--blue);
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .composer {
    display: flex;
    gap: 8px;
    padding: 10px max(12px, calc((100% - 860px) / 2));
    padding-bottom: max(10px, env(safe-area-inset-bottom));
    border-top: 1px solid var(--border);
    background: var(--panel);
  }
  .dim {
    opacity: 0.5;
  }
  .composer button:focus-visible {
    outline: 2px solid var(--fg);
    outline-offset: 2px;
  }
  .attach {
    align-self: flex-end;
    padding: 8px 6px;
    font-size: 18px;
    line-height: 1;
  }
  textarea {
    flex: 1;
    resize: none;
    min-height: 44px;
    max-height: 40vh;
    field-sizing: content;
  }
</style>
