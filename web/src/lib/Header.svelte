<script lang="ts">
  import EffortSelect from './EffortSelect.svelte'
  import { AGENTS, byAgent, type Agent, accountLabel, accountName, agentName as agentOfAccount, agentOf, api, confirmAsk, go, isConcierge, kTokens, run, s, shortPath, statusLabel, wsTitle, type Ws } from './store.svelte'

  let { ws }: { ws: Ws } = $props()
  let menu = $state(false)


  async function setAccount(e: Event) {
    const el = e.target as HTMLSelectElement
    const account = el.value
    // Show the current one again until the server says it changed.
    el.value = ws.account || 'default'
    // Another agent: a new conversation, so the user is told first.
    if (account !== 'auto' && agentOf(account) !== agent) {
      switchTo = account
      return
    }
    await run(api('PATCH', `/api/workspaces/${ws.id}`, { account }), "Couldn't change the account")
  }
  /** A switch to the other agent waiting for the user's OK (an account id). */
  let switchTo = $state<string | null>(null)
  // Another chat: not asked there. (Not on every update of this one: that
  // closed the question while it was being answered.)
  let askedIn = ''
  $effect(() => {
    if (ws.id !== askedIn) switchTo = null
    askedIn = ws.id
  })
  async function confirmSwitch() {
    const account = switchTo
    switchTo = null
    if (account) await run(api('PATCH', `/api/workspaces/${ws.id}`, { account }), "Couldn't switch the agent")
  }
  const agentName = (g: string) => AGENTS[g as Agent] ?? 'Claude'

  /** The chat's agent (its account's). Every account of every agent is in
   *  its menu, Claude's first: one of the other agent switches the chat to
   *  it, in a new conversation told this chat's recent messages. */
  const agent = $derived(agentOf(ws.account))
  /** Its name: "Claude", "Codex" or "Antigravity". */
  const who = $derived(agentOfAccount(ws.account))
  /** A job in its own worktree: whose checkout it is. */
  const jobTree = $derived.by(() => {
    const t = ws.job ? s.jobs.find((j) => j.id === ws.job)?.tree : undefined
    return t && !t.removed && ws.cwd.startsWith(t.path) ? t : undefined
  })
  const accounts = $derived(byAgent(s.accounts))

  function setMode(e: Event) {
    run(api('PATCH', `/api/workspaces/${ws.id}`, { permission_mode: (e.target as HTMLSelectElement).value }), "Couldn't change the permission mode")
  }

  async function act(a: string, failed?: string) {
    menu = false
    await run(api('POST', `/api/workspaces/${ws.id}/do/${a}`), failed)
  }

  /** The title, edited in place (a click on it). */
  let editing = $state<string | null>(null)
  async function saveTitle() {
    const t = editing?.trim()
    editing = null
    if (!t || t === wsTitle(ws)) return
    if (ws.job) await run(api('POST', `/api/jobs/${ws.job}/rename`, { title: t }), "Couldn't rename")
    else await run(api('PATCH', `/api/workspaces/${ws.id}`, { name: t }), "Couldn't rename")
  }
  function focus(el: HTMLInputElement) {
    el.focus()
    el.select()
  }

  async function rename() {
    menu = false
    // A job's chat renames its job (the title its page shows).
    if (ws.job) {
      const title = prompt('New job title', wsTitle(ws))
      if (title?.trim()) await run(api('POST', `/api/jobs/${ws.job}/rename`, { title }), "Couldn't rename")
      return
    }
    const name = prompt('New name', ws.name)
    if (name) await run(api('PATCH', `/api/workspaces/${ws.id}`, { name }), "Couldn't rename")
  }

  async function setEffort(effort: string) {
    await run(api('PATCH', `/api/workspaces/${ws.id}`, { effort }), "Couldn't change the effort")
  }
  async function setModel() {
    menu = false
    const model = prompt(`Model (e.g. opus, sonnet, haiku; empty for default). Applies the next time ${who} starts.`, ws.model ?? '')
    if (model !== null) await run(api('PATCH', `/api/workspaces/${ws.id}`, { model }), "Couldn't change the model")
  }

  async function remove() {
    menu = false
    const ok = await confirmAsk({ title: `Delete chat “${wsTitle(ws)}”?`, body: "Its conversation is deleted. This can't be undone.", confirm: 'Delete', cancel: 'Keep', danger: true })
    if (ok) await run(api('DELETE', `/api/workspaces/${ws.id}`), "Couldn't delete the chat")
  }

  async function clear() {
    menu = false
    const ok = await confirmAsk({ title: 'Start a new conversation?', body: `${who} forgets this one.`, confirm: 'Start new', cancel: 'Keep' })
    if (ok) await act('clear', "Couldn't start a new conversation")
  }
</script>

<header>
  <button class="ghost back navopen" onclick={() => (s.nav = true)} title="Show the list" aria-label="Show the list">☰</button>
  <div class="title">
    <div class="name">
      <span class="dot {ws.status}" aria-hidden="true"></span>
      {#if editing !== null}
        <input class="edit" bind:value={editing} use:focus onblur={saveTitle}
          onkeydown={(e) => { if (e.key === 'Enter') saveTitle(); else if (e.key === 'Escape') editing = null }}
          aria-label={ws.job ? 'Job title' : 'Name'} />
      {:else}
        {#if isConcierge(ws)}<img class="concierge" src="/api/avatar/concierge" alt="" />{/if}
        <h1 class="h"><button class="ghost titlebtn" title={ws.job ? 'Rename the job' : 'Rename'} onclick={() => (editing = wsTitle(ws))}>{wsTitle(ws)}</button></h1>
      {/if}
      <span class="status {ws.status}">{statusLabel(ws)}</span>
    </div>
    <div class="sub">
      {#if ws.branch}<span class="branch">⎇ {ws.branch}</span>{/if}
      <span class="path" title={shortPath(ws.cwd)}>{shortPath(ws.cwd)}</span>
      {#if jobTree}<span class="own" title={`This job's own git worktree, on branch ${jobTree.branch}, made from ${jobTree.base} of ${shortPath(jobTree.repo)}`}>· own worktree</span>{/if}
      {#if ws.trusted}<span class="trusted" title="Trusted: awak allows every action here without asking">· trusted</span>{/if}
      <span>· {ws.model || 'default model'}</span>
      <span>· {accountName(ws.account)}{agent === 'claude' ? '' : ` (${who})`}</span>
      {#if ws.context_tokens}<span class:big={ws.context_tokens > 120000} title="Context {who} reads on every turn. A new conversation is cheaper when it gets big.">· {kTokens(ws.context_tokens)} context</span>{/if}
    </div>
  </div>
  <!-- On a phone these go on a second row, so the title keeps the first. -->
  <div class="ctl">
  <!-- The phone (Claude's Remote Control): start it, or where it stands (green: connected, orange: connecting, grey: off). -->
  {#if ws.kind === 'chat' && (!ws.oneshot || ws.job) && agent === 'claude'}
    <button class="small phone" onclick={() => act('phone')} title="Continue on phone: Remote Control in the Claude app. The chat stays here too.">📱 Phone</button>
  {:else if ws.remote_control}
    {@const on = ws.status !== 'stopped' && ws.status !== 'error'}
    {@const st = ws.remote_url && on ? 'ok' : on ? 'wait' : 'off'}
    <a class="rc {st}" href={ws.remote_url ?? undefined} target="_blank" rel="noopener"
      title={st === 'ok' ? 'Connected: open it in the Claude app or at claude.ai/code' : st === 'wait' ? 'Connecting: Claude is starting Remote Control' : 'Not running: it starts again with your next message'}><i class="rcdot"></i>📱 Remote Control</a>
  {/if}
  {#if ws.chat_view}<button class="small ghost" onclick={() => (s.showTerminal[ws.id] = !s.showTerminal[ws.id])} title="Remote Control runs in a terminal; this chat shows it">{s.showTerminal[ws.id] ? 'Chat' : 'Terminal'}</button>{/if}
  {#if (ws.kind === 'chat' || ws.chat_view) && s.accounts.length > 1}
    <select aria-label="Account" value={ws.account || 'default'} onchange={setAccount} disabled={!!ws.moving_to || ws.status === 'working' || ws.status === 'waiting'}
      title={ws.moving_to ? 'Switching account…' : ws.status === 'working' || ws.status === 'waiting' ? 'Change the account when the chat is idle' : 'Account (the conversation moves with it; one of another agent starts a new one, told this chat)'}>
      {#each accounts as a}<option value={a.id}>{accountLabel(a)}</option>{/each}
    </select>
  {/if}
  <select aria-label="Permission mode" value={ws.permission_mode} onchange={setMode} title="Permission mode">
    {#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}
  </select>
  {#if ws.status === 'working' || ws.status === 'waiting'}
    <button class="danger small" title="Interrupt: stop the current turn" onclick={() => act('interrupt', "Couldn't stop it")}>Stop</button>
  {/if}
  </div>
  <div class="menuwrap">
    <button class="ghost" onclick={() => (menu = !menu)} title="More" aria-label="More" aria-haspopup="menu" aria-expanded={menu}>⋯</button>
    {#if menu}
      <div class="menu">
        <button onclick={rename}>{ws.job ? 'Rename job' : 'Rename'}</button>
        <button onclick={setModel}>Model…</button>
        {#if agent !== 'codex'}<label class="effort" title={`Higher thinks longer and uses more of the plan. Applies the next time ${who} starts.`}>Effort <EffortSelect value={ws.effort ?? ''} onpick={setEffort} /></label>{/if}
        <button onclick={() => { menu = false; go({ k: 'schedules' }) }}>Schedule a prompt…</button>
        <button onclick={clear}>New conversation</button>
        {#if ws.kind === 'chat'}<button onclick={() => {
            if (ws.trusted) act('untrust')
            else {
              menu = false
              confirmAsk({ title: 'Trust this chat?', body: `awak will allow every action here (commands, edits, pushes, merges) without asking. ${who}'s questions and plans still wait for you.`, confirm: 'Trust', cancel: 'Keep asking', danger: true }).then((ok) => { if (ok) act('trust') })
            }
          }}>{ws.trusted ? 'Stop trusting' : 'Trust this chat…'}</button>{/if}
        {#each ws.allow ?? [] as r}<button title="Remove this rule: it will ask again" onclick={() => { menu = false; run(api('PATCH', `/api/workspaces/${ws.id}`, { remove_rule: r }), "Couldn't remove the rule") }}>Stop always allowing {r.replace(/^Bash:/, '')}</button>{/each}
        {#if ws.kind === 'terminal'}<button onclick={() => act('chat')} title="Closes the terminal {who}; the same conversation goes on here in chat mode (Remote Control ends)">{ws.chat_view ? 'Stop Remote Control' : 'Back to chat mode'}</button>{/if}
        {#if !ws.crew && !isConcierge(ws)}<button onclick={() => act(ws.archived ? 'unarchive' : 'archive')}>{ws.archived ? 'Unarchive' : 'Archive (hide from the list)'}</button>{/if}
        {#if ws.kind === 'terminal' && ws.status === 'stopped'}
          <button onclick={() => act('start')}>Start {who}</button>
        {/if}
        {#if ws.status !== 'stopped'}<button onclick={() => act('stop')} title={`Ends the ${who} process (frees memory); your next message starts it again`}>End session</button>{/if}
        {#if ws.oneshot}<button onclick={() => act('keep')}>Keep as a chat</button>{/if}
        {#if !ws.crew || ws.job}<button class="red" onclick={remove}>Delete chat</button>{/if}
      </div>
    {/if}
  </div>
</header>
{#if switchTo}
  <!-- A switch to the other agent: what carries over and what does not, first. -->
  {@const to = agentName(agentOf(switchTo))}
  {@const from = agentName(agent)}
  <div class="agentwarn" role="alertdialog" aria-label="Switch agent">
    <b>⚠ Switch this chat from {from} to {to} ({s.accounts.find((a) => a.id === switchTo)?.name})?</b>
    <p>{to} goes on with this conversation: its messages, the commands and tools {from} ran and their output (long output shortened) are carried over. What does not carry over: {from}'s own reasoning, images, and in a very long chat the oldest part, which {to} gets as a short summary. Switching may take a moment.</p>
    <div class="row"><button class="primary small" onclick={confirmSwitch}>Switch to {to}</button><button class="ghost small" onclick={() => (switchTo = null)}>Cancel</button></div>
  </div>
{/if}

<style>
  .effort {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
  }
  .concierge {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    flex: none;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
  }
  .back {
    display: none;
    font-size: 22px;
    padding: 0 8px;
  }
  .title {
    flex: 1;
    min-width: 0;
  }
  .name {
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .h {
    margin: 0;
    font: inherit;
    min-width: 0;
    display: flex;
  }
  .titlebtn {
    font: inherit;
    border-color: transparent;
    padding: 0 4px;
    margin: 0 -4px;
    border-radius: var(--r-sm);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .titlebtn:hover {
    background: var(--panel2);
  }
  .edit {
    font: inherit;
    padding: 2px 6px;
    min-width: 0;
    flex: 1;
    max-width: 480px;
  }
  .status {
    font-size: var(--fs-xs);
    font-weight: 500;
    color: var(--muted);
  }
  .status.working {
    color: var(--blue);
  }
  .status.waiting {
    color: var(--orange);
  }
  .status.error {
    color: var(--red);
  }
  .sub {
    font-size: var(--fs-xs);
    color: var(--muted);
    display: flex;
    gap: 6px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* A long folder gives way first (cut with …), the rest stays whole. */
  .sub .path {
    min-width: 3em;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sub > span:not(.path) {
    flex: none;
  }
  .own {
    color: var(--purple);
  }
  .branch {
    color: var(--purple);
  }
  .big {
    color: var(--orange);
  }
  select {
    max-width: 200px;
  }
  .menuwrap {
    position: relative;
  }
  .menu {
    position: absolute;
    right: 0;
    top: 110%;
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 4px;
    display: flex;
    flex-direction: column;
    min-width: 200px;
    z-index: 20;
    box-shadow: 0 8px 24px var(--shadow-pop);
  }
  .menu button {
    background: transparent;
    border: none;
    text-align: left;
    padding: 8px 10px;
  }
  .menu button:hover {
    background: var(--panel);
  }
  .red {
    color: var(--red);
  }
  .ctl {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  @media (max-width: 900px) {
    .back {
      display: block;
    }
    select {
      max-width: 175px;
    }
  }
  /* A phone: back, title and ⋯ on the first row; the account, mode, Stop
     and Remote Control on the second, sharing its width. */
  .agentwarn {
    padding: 10px 16px;
    background: var(--panel2);
    border: 1px solid var(--orange);
    font-size: 13px;
  }
  .agentwarn b {
    color: var(--orange);
  }
  .agentwarn p {
    margin: 4px 0 8px;
  }
  .agentwarn .row {
    display: flex;
    gap: 8px;
  }
  @media (max-width: 640px) {
    header {
      flex-wrap: wrap;
      row-gap: 6px;
      padding: 6px 8px;
    }
    .back {
      padding: 0 4px;
    }
    .menuwrap {
      order: 2;
    }
    .ctl {
      order: 3;
      flex: 1 1 100%;
      min-width: 0;
      flex-wrap: wrap;
    }
    .ctl select {
      flex: 1 1 160px;
      min-width: 0;
      max-width: none;
      padding: 4px 8px;
      font-size: 14px;
    }
  }
  .rc {
    font-size: var(--fs-sm);
    white-space: nowrap;
    text-decoration: none;
    padding: 4px 8px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .trusted {
    color: var(--orange);
  }
  .rcdot { display: inline-block; width: 8px; height: 8px; border-radius: 50%; margin-right: 5px; background: var(--muted); vertical-align: middle; }
  .rc.ok .rcdot { background: var(--green); }
  .rc.wait .rcdot { background: var(--orange); }
</style>
