<script lang="ts">
  import { onMount } from 'svelte'
  import { Terminal } from '@xterm/xterm'
  import { FitAddon } from '@xterm/addon-fit'
  import '@xterm/xterm/css/xterm.css'
  import { api, run, type Ws } from './store.svelte'
  import Header from './Header.svelte'

  let { ws }: { ws: Ws } = $props()
  let el: HTMLElement
  let socket: WebSocket | null = null
  let term: Terminal
  let closed = $state(false)
  let quick = $state('')

  function input(data: string) {
    if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ i: data }))
  }

  function open(fit: FitAddon) {
    const proto = location.protocol === 'https:' ? 'wss' : 'ws'
    const sock = new WebSocket(`${proto}://${location.host}/ws/term/${ws.id}`)
    sock.binaryType = 'arraybuffer'
    socket = sock
    closed = false
    sock.onopen = () => {
      fit.fit()
      sock.send(JSON.stringify({ r: [term.cols, term.rows] }))
    }
    sock.onmessage = (e) => term.write(new Uint8Array(e.data))
    sock.onclose = () => {
      if (socket === sock) closed = true
    }
  }

  onMount(() => {
    term = new Terminal({
      fontFamily: 'ui-monospace, "JetBrains Mono", Menlo, Consolas, monospace',
      fontSize: matchMedia('(max-width: 760px)').matches ? 12 : 13.5,
      theme: { background: '#0f1115', foreground: '#d8dbe2', cursor: '#e8a15c' },
      scrollback: 5000,
      allowProposedApi: true,
    })
    const fit = new FitAddon()
    term.loadAddon(fit)
    term.open(el)
    term.onData(input)
    open(fit)
    const ro = new ResizeObserver(() => {
      fit.fit()
      if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ r: [term.cols, term.rows] }))
    })
    ro.observe(el)
    term.focus()
    api('POST', `/api/workspaces/${ws.id}/do/seen`).catch(() => {})
    ;(window as any).__reconnect = () => open(fit)
    return () => {
      ro.disconnect()
      const sk = socket
      socket = null
      sk?.close()
      term.dispose()
    }
  })

  const keys: [string, string][] = [
    ['Esc', '\x1b'],
    ['Tab', '\t'],
    ['⇧Tab', '\x1b[Z'],
    ['↑', '\x1b[A'],
    ['↓', '\x1b[B'],
    ['^C', '\x03'],
    ['⏎', '\r'],
  ]

  async function sendQuick(e: Event) {
    e.preventDefault()
    if (!quick.trim()) return
    await api('POST', `/api/workspaces/${ws.id}/send`, { text: quick }).catch(() => {})
    quick = ''
  }
</script>

<Header {ws} />
<div class="wrap">
  <div class="term" bind:this={el}></div>
  {#if closed}
    <div class="closed">
      Lost the connection to the terminal. <button onclick={() => (window as any).__reconnect?.()}>Reconnect</button>
    </div>
  {/if}
</div>
<div class="bar">
  {#each keys as [label, seq]}
    <button class="small" onclick={() => { input(seq); term.focus() }}>{label}</button>
  {/each}
  <form onsubmit={sendQuick}>
    <input bind:value={quick} placeholder="Send a prompt…" />
  </form>
</div>

<style>
  .wrap {
    flex: 1;
    min-height: 0;
    position: relative;
    background: #0f1115;
  }
  .term {
    position: absolute;
    inset: 6px 4px 0 8px;
  }
  .closed {
    position: absolute;
    top: 10px;
    right: 10px;
    background: var(--panel2);
    border: 1px solid var(--border);
    padding: 6px 10px;
    border-radius: 8px;
  }
  .bar {
    display: flex;
    gap: 6px;
    padding: 6px 8px;
    padding-bottom: max(6px, env(safe-area-inset-bottom));
    border-top: 1px solid var(--border);
    background: var(--panel);
    overflow-x: auto;
  }
  .bar form {
    flex: 1;
    min-width: 160px;
    display: flex;
  }
  .bar input {
    flex: 1;
  }
</style>
