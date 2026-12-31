<script lang="ts">
  import EffortSelect from './EffortSelect.svelte'
  import { onMount, tick } from 'svelte'
  import { leaving, api, confirmAsk, run, s, toast, type Settings, type View, SIDEBAR_SECTIONS, sidebarOrder } from './store.svelte'
  import TopBar from './TopBar.svelte'
  import { effortName, effortsOf, modelChoices, modelFor } from './models'
  import * as push from './push'
  import AccountSelect from './AccountSelect.svelte'
  import PluginsSettings from './PluginsSettings.svelte'
  import { AGENTS, agentOf, byAgent, go, windowTags, budgetInput, parseBudget, shortOfReset, usd, type Account } from './store.svelte'

  let status: Record<string, { logged_in: boolean; email: string | null; expires: string | null; model?: string | null; effort?: string | null; slack?: boolean | null } | 'checking'> = $state({})

  async function check(id: string) {
    status[id] = 'checking'
    const r = await run(api('POST', `/api/accounts/${id}/status`), "Couldn't check the account")
    if (r) status[id] = r
    else delete status[id]
  }
  onMount(() => s.accounts.forEach((a) => check(a.id)))

  /** The accounts in the order set (as app.rs in_order). */
  const ordered = $derived.by(() => {
    const o = f.account_order ?? []
    const at = (id: string) => (o.includes(id) ? o.indexOf(id) : o.length)
    return [...s.accounts].sort((a, b) => at(a.id) - at(b.id))
  })
  function move(i: number, by: number) {
    const ids = ordered.map((a) => a.id)
    ;[ids[i], ids[i + by]] = [ids[i + by], ids[i]]
    f.account_order = ids
  }
  /** Accounts whose model is typed, not picked. */
  let typing: Record<string, boolean> = $state({})
  function setModel(id: string, agent: string, m: string) {
    const { [id]: _, ...rest } = f.account_models ?? {}
    f.account_models = m.trim() ? { ...rest, [id]: m } : rest
    // An effort the new model does not take goes.
    const e = f.account_efforts?.[id]
    if (!typing[id] && e && !effortsOf(agent, modelFor(f, agent, id)).includes(e)) setAccountEffort(id, '')
  }
  function setAccountEffort(id: string, e: string) {
    const { [id]: _, ...rest } = f.account_efforts ?? {}
    f.account_efforts = e ? { ...rest, [id]: e } : rest
  }
  function addAccount() {
    f.accounts = [...f.accounts, { id: '', name: '', config_dir: '' }]
  }
  /** A Codex account; the first on Codex's own login (~/.codex). */
  function addCodex() {
    const first = !f.accounts.some((a) => a.agent === 'codex')
    f.accounts = [...f.accounts, { id: '', name: first ? 'Codex' : '', config_dir: first ? '~/.codex' : '', agent: 'codex' }]
  }
  /** The Antigravity account: one, as its command line keeps one sign-in. */
  function addAntigravity() {
    f.accounts = [...f.accounts, { id: '', name: 'Google', config_dir: '', agent: 'antigravity' }]
  }
  function setFallback(from: string, to: string) {
    const next = { ...(f.account_fallback ?? {}) }
    if (to) next[from] = to
    else delete next[from]
    f.account_fallback = next
  }
  /** Codex sign-ins waiting for the user: the link and the code. */
  let codexLogin: Record<string, { url: string; code: string }> = $state({})
  async function removeAccount(a: Account) {
    if (await confirmAsk({ title: `Remove account “${a.name || 'this account'}” from awak?`, body: 'Its config folder and login are kept on the server. It goes when you save settings.', confirm: 'Remove', cancel: 'Keep', danger: true }))
      f.accounts = f.accounts.filter((x) => x !== a)
  }
  async function signIn(id: string) {
    const w = await run(api('POST', `/api/accounts/${id}/login`), "Couldn't start the sign-in")
    if (w?.codex) codexLogin[id] = w.codex
    else if (w) go({ k: 'ws', id: w.id })
  }
  const pct = (id: string, k: 'five_hour' | 'seven_day') => {
    const u = s.usages[id]?.[k]
    // A window past its reset is empty again.
    return u ? `${u[1] > 0 && u[1] * 1000 <= Date.now() ? 0 : Math.round(u[0] * 100)}%` : '–'
  }

  let f: Settings = $state({ ...s.settings! })
  // Settings → Jira: the JIRA_* variables the server found (no token), and Test.
  let jenv = $state(s.jira)
  let jiraTesting = $state(false)
  let jiraResult = $state<{ ok: boolean; text: string } | null>(null)
  // The job and user the server found in JENKINS_* variables (no token).
  let ken = $state(s.jenkins)
  let jenkinsTesting = $state(false)
  let jenkinsResult = $state<{ ok: boolean; text: string } | null>(null)
  async function jenkinsTest() {
    jenkinsTesting = true
    jenkinsResult = null
    try {
      const r: any = await api('POST', '/api/jenkins/test')
      if (r.jenkins) ken = s.jenkins = r.jenkins
      jenkinsResult = r.ok ? { ok: true, text: r.ok } : { ok: false, text: r.error }
    } catch (e: any) {
      jenkinsResult = { ok: false, text: e?.message ?? String(e) }
    } finally {
      jenkinsTesting = false
    }
  }
  async function jiraTest() {
    jiraTesting = true
    jiraResult = null
    try {
      const r: any = await api('POST', '/api/jira/test')
      jiraResult = r.ok ? { ok: true, text: r.ok } : { ok: false, text: r.error }
      if (r.jira) jenv = s.jira = r.jira
    } catch (e: any) {
      jiraResult = { ok: false, text: e?.message ?? String(e) }
    } finally {
      jiraTesting = false
    }
  }
  // The day budget as typed ("$10", "20M"): kept in dollars as it is typed.
  let dayText = $state(budgetInput(s.settings?.day_budget))
  /** Crew members with an account of their own: the order does not apply to them. */
  const fixedCrew = $derived(s.crews.filter((c) => !c.archived_at && c.account && c.account !== 'auto'))
  const dayParsed = $derived(parseBudget(dayText, s.forecasts?.rate ?? 0.7e-6))
  function dayInput(v: string) {
    dayText = v
    const b = parseBudget(v, s.forecasts?.rate ?? 0.7e-6)
    if (!(b instanceof Error)) f.day_budget = b ?? 0
  }
  const TABS: [string, string][] = [['general', 'General'], ['accounts', 'Accounts'], ['speed', 'Speed and tokens'], ['chat', 'Slack and Teams'], ['jira', 'Jira'], ['backup', 'Backup'], ['plugins', 'Plugins']]
  // Another page may open a tab (a ticket's "Jira settings").
  let tab = $state(s.settingsTab || 'general')
  s.settingsTab = ''
  // As opened (or last saved): a change is what differs.
  let base = $state(JSON.stringify(s.settings))
  const dirty = $derived(JSON.stringify(f) !== base)
  // Where the user went with changes not saved: asked first.
  let pending: View | null = $state(null)
  onMount(() => {
    leaving.guard = (v) => {
      if (!dirty) return true
      pending = v
      return false
    }
    const unload = (e: BeforeUnloadEvent) => {
      if (dirty) e.preventDefault()
    }
    window.addEventListener('beforeunload', unload)
    return () => {
      leaving.guard = null
      window.removeEventListener('beforeunload', unload)
    }
  })
  function goOn() {
    const v = pending
    pending = null
    if (v) go(v)
  }
  async function saveAndLeave() {
    await save()
    if (!dirty) goOn()
  }
  function discard() {
    f = { ...s.settings! }
    base = JSON.stringify(f)
    goOn()
  }
  let saved = $state(false)
  let backingUp = $state(false)
  let restorePath = $state('')
  let restoring = $state(false)
  async function restoreNow() {
    if (!(await confirmAsk({ title: `Restore ${restorePath.trim()}?`, body: "awak starts again and replaces its chats, crew and settings here with the backup's. This can't be undone.", confirm: 'Restore and restart', cancel: 'Keep what is here', danger: true }))) return
    restoring = true
    if ((await run(api('POST', '/api/restore', { path: restorePath.trim() }), "Couldn't restore the backup")) === undefined) {
      restoring = false
      return
    }
    setTimeout(() => location.reload(), 15_000)
  }
  // The awak for Teams extension, as the server sees it.
  let ext = $state<{ connected: boolean; connecting: boolean; outdated: [string, string] | null; note: string | null } | null>(null)
  $effect(() => {
    if (tab === 'chat') api('POST', '/api/extension/status', {}).then((r) => (ext = r)).catch(() => {})
  })
  async function backupNow() {
    backingUp = true
    const f = await run(api<string>('POST', '/api/backup', {}), "Couldn't back up")
    backingUp = false
    if (f) toast({ ws: null, title: 'Backed up', body: f })
  }
  // The extension's folder (where awak keeps it up to date).
  let extDir = $state('')
  let syncing = $state(false)
  async function extFolder() {
    const r = await api<{ dir: string }>('POST', '/api/extension/folder', {}).catch(() => null)
    if (r) extDir = r.dir
  }
  async function syncExt() {
    syncing = true
    const r = await run(api<{ dir: string; version: string }>('POST', '/api/extension/sync', {}), "Couldn't sync the extension")
    syncing = false
    if (r) {
      extDir = r.dir
      toast({ ws: null, title: 'Teams extension synced', body: `Version ${r.version} written to ${r.dir}. In chrome://extensions, click reload on it if Chrome has it loaded.` })
    }
  }
  let pushOn = $state(false)
  let pushBusy = $state(false)
  const why = push.blocker()

  onMount(async () => {
    extFolder()
    pushOn = !!(await push.current().catch(() => null))
  })

  async function save(e?: Event) {
    e?.preventDefault()
    if (dayParsed instanceof Error) {
      toast({ ws: null, title: "Couldn't save: the day budget", body: dayParsed.message })
      return
    }
    const r = await run(api<Settings>('PUT', '/api/settings', { ...f, crew_max_subagents: Number(f.crew_max_subagents), idle_stop_minutes: Number(f.idle_stop_minutes), compact_at_tokens: Number(f.compact_at_tokens), backup_hours: Number(f.backup_hours), forecast_warn_hours: Number(f.forecast_warn_hours) }), "Couldn't save settings")
    if (r) {
      // Accounts got ids and folders on the server; reload them.
      const st = await api('POST', '/api/state')
      s.accounts = st.accounts
      s.accounts.forEach((a) => status[a.id] ?? check(a.id))
      s.settings = r
      f = { ...r }
      base = JSON.stringify(f)
      extFolder()
      saved = true
      setTimeout(() => (saved = false), 2000)
    }
  }

  async function togglePush() {
    pushBusy = true
    try {
      if (pushOn) await push.disable()
      else await push.enable()
      pushOn = !pushOn
    } catch (e: any) {
      toast({ ws: null, title: pushOn ? "Couldn't turn notifications off" : "Couldn't turn notifications on", body: e.message })
    } finally {
      pushBusy = false
    }
  }

  /** Back to the defaults; accounts and knowledge folders are kept. */
  let resetDone = $state(false)
  function reset() {
    if (!s.defaults) return
    f = { ...s.defaults, accounts: f.accounts, knowledge: f.knowledge }
    resetDone = true
  }
  // The unsaved-changes question takes focus when it shows.
  let leaveBtn = $state<HTMLButtonElement>()
  $effect(() => {
    if (pending) tick().then(() => leaveBtn?.focus())
  })
  const accountNameOf = (id: string) => (id === 'default' ? 'Default' : (s.accounts.find((a) => a.id === id)?.name ?? id))

  async function signOut() {
    await push.disable().catch(() => {})
    await api('POST', '/api/logout').catch(() => {})
    location.reload()
  }
  /** Teams signed in in awak's browser, from the inbox's last look. */
</script>

{#snippet opt(label: string, note: string)}
  <span><b>{label}</b><span class="note2">{note}</span></span>
{/snippet}

<TopBar title="Settings" sub={`awak ${s.version}${s.version?.includes('-') ? ' (beta)' : ''} on ${s.host}`} />
{#if pending}
  <div class="unsaved" role="alertdialog" aria-labelledby="unsaved-q">
    <span id="unsaved-q">You changed settings without saving them.</span>
    <button class="small primary" bind:this={leaveBtn} onclick={saveAndLeave}>Save and leave</button>
    <button class="small" onclick={discard}>Discard</button>
    <button class="small ghost" onclick={() => (pending = null)}>Stay</button>
  </div>
{/if}
<div class="page">
  <form class="page-body" onsubmit={save}>
    <!-- One tab at a time: the page was too long to read. -->
    <div class="tabs" role="group" aria-label="Settings sections">
      {#each TABS as [k, name] (k)}
        <button type="button" aria-current={tab === k ? 'true' : undefined} class="tab seg" onclick={() => (tab = k)}>{name}</button>
      {/each}
    </div>
    {#if tab === 'general'}
    <section class="card">
      <h3>Sidebar</h3>
      <p class="muted small">The order of the sidebar's sections, top to bottom.</p>
      {#each sidebarOrder(f.sidebar_order) as key, i (key)}
        {@const all = sidebarOrder(f.sidebar_order)}
        {@const label = SIDEBAR_SECTIONS.find(([k]) => k === key)?.[1] ?? key}
        <div class="row order">
          <span class="grow">{label}</span>
          <button type="button" class="small iconbtn" disabled={i === 0} aria-label={`Move ${label} up`} onclick={() => { const o = [...all]; [o[i - 1], o[i]] = [o[i], o[i - 1]]; f.sidebar_order = o }}>↑</button>
          <button type="button" class="small iconbtn" disabled={i === all.length - 1} aria-label={`Move ${label} down`} onclick={() => { const o = [...all]; [o[i + 1], o[i]] = [o[i], o[i + 1]]; f.sidebar_order = o }}>↓</button>
        </div>
      {/each}
    </section>
    {/if}

    {#if tab === 'general'}
    <section class="card">
      <h3>This device</h3>
      <div class="row between">
        <div>
          <b>Notifications</b>
          <div class="muted small">When an agent finishes, needs permission or asks you something, even while awak is closed.</div>
        </div>
        {#if !why}
          <button type="button" class={pushOn ? '' : 'primary'} disabled={pushBusy} onclick={togglePush}>{pushOn ? 'Turn off' : 'Turn on'}</button>
        {/if}
      </div>
      {#if why}<p class="note">{why}</p>{/if}
      {#if pushOn}<button type="button" class="small" onclick={() => run(api('POST', '/api/push/test'), "Couldn't send a test notification")}>Send a test notification</button>{/if}
      <div class="row between top-gap">
        <span class="muted small">Signed in on this device.</span>
        <button type="button" class="danger small" onclick={signOut}>Sign out</button>
      </div>
    </section>
    {/if}

    {#if tab === 'accounts'}
    <section class="card">
      <h3>Claude accounts</h3>
      {#snippet capBox(id: string, week: boolean)}
        {@const caps = week ? (f.account_week_caps ?? f.account_caps ?? {}) : (f.account_caps ?? {})}
        <label class="cap" title={week ? 'Use up to this much of its week. Past it, chats move to another account, and nothing new starts on it until the week resets. It is not a hard stop: a long turn, background work or Claude run outside awak can still go over it.' : 'Use up to this much of its 5-hour window. Past it, chats move to another account (compacting here first), and nothing new starts on it. It is not a hard stop: a long turn, background work or Claude run outside awak can still go over it.'}>
          · stop at <input type="number" min="1" max="100" placeholder="100" value={caps[id] ?? ''} aria-label={`${week ? 'Week' : '5-hour'} cap for ${accountNameOf(id)} (percent)`}
            oninput={(e) => {
              const n = Number(e.currentTarget.value)
              const next = { ...caps }
              if (n >= 1 && n < 100) next[id] = Math.round(n)
              else delete next[id]
              if (week) f.account_week_caps = next
              else {
                // The week keeps the caps it had (they used to count for both).
                if (!f.account_week_caps) f.account_week_caps = { ...(f.account_caps ?? {}) }
                f.account_caps = next
              }
            }} /> %
        </label>
      {/snippet}
      <!-- One account: who it is and its buttons, its settings, its plan's
           use with the caps, and where that is headed. -->
      {#snippet card(a: Account, saved: Account | undefined)}
        {@const agent = a.agent ?? 'claude'}
        {@const id = saved?.id ?? ''}
        {@const fixed = id === 'default'}
        {@const st = saved ? status[id] : undefined}
        {@const known = st && st !== 'checking' ? st : undefined}
        <div class="acctbox" data-account={id}>
          <div class="who">
            {#if fixed}<b>Default</b>{:else}<input class="name" bind:value={a.name} placeholder={`Name, e.g. ${agent === 'claude' ? 'Work' : agent === 'codex' ? 'Codex' : 'Google'}`} aria-label={agent === 'claude' ? 'Account name' : `${AGENTS[agent]} account name`} />{/if}
            <span class="email small">{#if !saved}<span class="muted">Save settings to sign in</span>{:else if st === 'checking'}<span class="muted">checking…</span>{:else if known}<span class:ok={known.logged_in} class:bad={!known.logged_in}>{known.logged_in ? (known.email ?? 'signed in') : 'not signed in'}</span>{/if}</span>
            <span class="act">
              {#if saved && !known?.logged_in && (known || (!fixed && st !== 'checking'))}<button type="button" class="small primary" onclick={() => signIn(id)}>Sign in</button>
              {:else if saved && !fixed && agent === 'claude'}<button type="button" class="small" onclick={() => signIn(id)}>Open</button>
              {:else if saved && !fixed}<button type="button" class="small" onclick={() => check(id)}>Check</button>{/if}
              {#if !fixed}<button type="button" class="small ghost danger" aria-label={`Remove account ${a.name || '(unnamed)'}`} title="Remove account" onclick={() => removeAccount(a)}>✕</button>{/if}
            </span>
          </div>
          {#if known?.logged_in && known.slack != null}
            <div class="row small"><span class:ok={known.slack} class:muted={!known.slack}>{known.slack ? 'Slack connected' : 'Slack not connected'}</span><button type="button" class="small ghost" onclick={() => check(id)}>Check again</button>
              {#if !known.slack}<span class="muted grow">awak's chats use the connectors of this account on claude.ai: connect Slack there (Settings → Connectors). A sign-in to the Slack plugin in the terminal may not count.</span>{/if}</div>
          {/if}
          <div class="set">
            {#if fixed}<div class="field">Config folder<span class="fixed">~/.claude</span></div>
            {:else if agent !== 'antigravity'}
              <label class="field">Config folder
                <input bind:value={a.config_dir} aria-label={`Config folder of ${a.name || 'this account'}`} placeholder={`~/.${agent}-${(a.name || 'name').toLowerCase().replace(/[^a-z0-9]+/g, '-')}`} />
              </label>
            {/if}
            {#if saved}
              {@const now = f.account_models?.[id] ?? ''}
              {@const without = modelFor({ ...f, account_models: {} }, agent, id)}
              {@const takes = effortsOf(agent, now || without)}
              <label class="field">Model for new chats
                {#if typing[id]}<input value={now} oninput={(e) => setModel(id, agent, e.currentTarget.value)} placeholder="the model's name" />
                {:else}
                  <select value={now} onchange={(e) => (e.currentTarget.value === '\0' ? (typing[id] = true) : setModel(id, agent, e.currentTarget.value))}>
                    <option value="">{without ? `As new work (${without})` : `${AGENTS[agent]}'s default${known?.model ? ` (${known.model})` : ''}`}</option>
                    {#each modelChoices(agent) as m}<option value={m}>{m}</option>{/each}
                    {#if now && !modelChoices(agent).includes(now)}<option value={now}>{now}</option>{/if}
                    <option value={'\0'}>Another, by name…</option>
                  </select>
                {/if}
              </label>
              {#if takes.length}
                <label class="field">Effort
                  <select value={f.account_efforts?.[id] ?? ''} onchange={(e) => setAccountEffort(id, e.currentTarget.value)}>
                    <option value="">{f.effort ? `As new work (${effortName(f.effort)})` : `${AGENTS[agent]}'s default${known?.effort ? ` (${effortName(known.effort)})` : ''}`}</option>
                    {#each takes as e}<option value={e}>{effortName(e)}</option>{/each}
                  </select>
                </label>
              {/if}
            {/if}
          </div>
          {#if saved}
            {@const tags = agent === 'claude' ? ['5 hours', 'Week'] : windowTags(id).map((t) => (t === 'week' ? 'Week' : t === '5 h' ? '5 hours' : t))}
            <!-- Where its windows are headed at the current pace. -->
            {@const ws = (s.forecasts?.accounts.find((x) => x.id === id)?.windows ?? []).filter((w) => w.text)}
            <div class="plan small">
              <!-- A plan with one window (Codex's Free: 30 days) shows that one. -->
              {#each agent !== 'claude' && s.usages[id]?.seven_day && !s.usages[id]?.five_hour ? [true] : [false, true] as week}
                {@const used = pct(id, week ? 'seven_day' : 'five_hour')}
                <span class="muted">{tags[week ? 1 : 0]} <span class="used">{used === '–' ? 'no use yet' : `${used} used`}</span> {@render capBox(id, week)}</span>
              {/each}
            </div>
            {#if ws.length}<div class="small muted forecast" class:warn={ws.some(shortOfReset)}>Forecast: {ws.map((w) => w.text).join(' · ')}</div>{/if}
            {#if codexLogin[id]}
              <div class="small codexlogin">Open <a href={codexLogin[id].url} target="_blank" rel="noopener">{codexLogin[id].url}</a> and enter the code <code class="code">{codexLogin[id].code}</code> (it expires in 15 minutes), then press <button type="button" class="small" onclick={() => { delete codexLogin[id]; check(id) }}>Done</button></div>
            {/if}
          {/if}
        </div>
      {/snippet}
      {#snippet cards(agent: string)}
        {#each f.accounts.filter((x) => (x.agent ?? 'claude') === agent) as a}{@render card(a, s.accounts.find((x) => x.id && x.id === a.id))}{/each}
      {/snippet}
      <p class="muted small">Each signs in with its own config folder on the server (<code>CLAUDE_CONFIG_DIR</code>), so several plans work side by side.</p>
      {#each s.accounts.filter((a) => a.id === 'default') as a}{@render card(a, a)}{/each}
      {@render cards('claude')}
      <div class="row"><button type="button" class="small" onclick={addAccount}>+ Add account</button><span class="muted small">Sign in opens Claude in a terminal: follow it, open the link, paste the code back.</span></div>
      <h3 class="sub">Codex accounts</h3>
      <p class="muted small">A chat runs on Codex when its account is a Codex one (the Agent menu in a chat switches). Each signs in with its own folder on the server (<code>CODEX_HOME</code>). Its effort is set in its config.toml.</p>
      {@render cards('codex')}
      <div class="row"><button type="button" class="small" onclick={addCodex}>+ Add Codex account</button><span class="muted small">Sign in shows a link and a code: open the link, sign in with your ChatGPT account, enter the code.</span></div>
      <h3 class="sub">Antigravity account</h3>
      <p class="muted small">Google's agent, run through its own command line (<code>agy</code>), which must be installed on the server. It keeps one sign-in, so awak has one account for it.</p>
      {@render cards('antigravity')}
      {#if f.accounts.some((x) => x.agent === 'antigravity')}
        {#if s.agyMemory}<label class="check"><input type="checkbox" bind:checked={f.agy_in_memory} />{@render opt('Keep its conversations in memory', "agy writes long replies to disk many times over; this avoids it. A restart of the server clears them: awak's chats then go on from awak's own record, but conversations started with agy in a terminal are lost. Takes effect once no Antigravity chat is running.")}</label>{/if}
      {:else}
        <div class="row"><button type="button" class="small" onclick={addAntigravity}>+ Add Antigravity account</button><span class="muted small">Sign in opens a terminal: open the link, sign in with your Google account, paste the code back there.</span></div>
      {/if}
      {#if ordered.length > 1}
        <h3 class="sub">Order</h3>
        <p class="muted small">How the sidebar's plan bars and the account menus list them.</p>
        <ol class="order">
          {#each ordered as a, i (a.id)}
            <li><span class="grow">{a.name}</span>
              <button type="button" class="small ghost" disabled={i === 0} aria-label={`Move ${a.name} up`} onclick={() => move(i, -1)}>↑</button>
              <button type="button" class="small ghost" disabled={i === ordered.length - 1} aria-label={`Move ${a.name} down`} onclick={() => move(i, 1)}>↓</button></li>
          {/each}
        </ol>
        <label class="check"><input type="checkbox" bind:checked={f.accounts_in_order} />{@render opt('Use them in this order', 'Auto, and chats that move at a limit or cap, use the first account here that is signed in and has plan left, then the next one, across Claude, Codex and Antigravity. A chat that changes agent takes its conversation along. Once an earlier one has plan again, they go back to it with their next message; a chat whose account you picked stays. Off: the one with the most plan left.')}</label>
        {#if f.accounts_in_order && f.account !== 'auto'}<p class="small warn">New work and crew is set to one account (below): set it to Auto for new work to follow this order.</p>{/if}
        {#if f.accounts_in_order && fixedCrew.length}<p class="small warn">Set to one account, so not in this order: {fixedCrew.map((c) => `${c.name} (${accountNameOf(c.account!)})`).join(', ')}. Pick Auto on their page to change that.</p>{/if}
      {/if}
      {#if !f.accounts_in_order && new Set(s.accounts.map((a) => a.agent ?? 'claude')).size > 1}
        <h3 class="sub">When an account runs out</h3>
        <p class="muted small">Chats first move to another account of the same agent that has plan left. If there is none, they do this. The new agent is told the conversation so far.</p>
        <div class="fields fallback">
          {#each byAgent(s.accounts) as a}
            <label class="field">{AGENTS[a.agent ?? 'claude']} · {a.name}
              <select value={f.account_fallback?.[a.id] ?? ''} onchange={(e) => setFallback(a.id, e.currentTarget.value)}>
                <option value="">Wait for its reset</option>
                <option value="auto">Move to the most plan left</option>
                {#each byAgent(s.accounts).filter((b) => agentOf(b.id) !== agentOf(a.id)) as b}<option value={b.id}>Move to {AGENTS[b.agent ?? 'claude']} · {b.name}</option>{/each}
              </select>
            </label>
          {/each}
        </div>
        {#if !f.auto_switch_account}<p class="muted small">Chats stay where they are now: “Switch account at a usage limit” is off (Speed and tokens).</p>{/if}
      {/if}
      <div class="fields">
        <AccountSelect bind:value={f.account} label="New work and crew" />
        <label class="field">Reviews
          <select bind:value={f.review_account}>
            <option value="">Same as new work</option>
            <option value="auto">Auto</option>
            {#each s.accounts as a}<option value={a.id}>{a.name}{a.agent && a.agent !== 'claude' ? ` (${AGENTS[a.agent]})` : ''}</option>{/each}
          </select>
        </label>
      </div>
      <p class="muted small">Auto starts new work on the account with the most plan left, or the first in your order (above). For reviews, pick the account where Slack or Teams is connected.</p>
      <label class="field">Review model
        <input bind:value={f.review_model} placeholder="same as new work, e.g. opus or sonnet" list="models" />
      </label>
      <p class="muted small">The model new review chats use. Empty: the Model for new work, else Claude Code's default for the review's account.</p>
      <label class="field">Review effort
        <EffortSelect bind:value={f.review_effort} none="Same as other chats" />
      </label>
      <label class="field">Code reviews run
        <select bind:value={f.review_runner}>
          <option value="jenkins">On Jenkins</option>
          <option value="local">Here, in the review's chat</option>
        </select>
      </label>
      {#if f.review_runner === 'jenkins'}
        <p class="muted small">{f.jenkins_review_job.trim() || ken?.job ? "awak starts this job and waits without using Claude; the review's chat then checks the findings and posts the verdict. With Auto review on, that is every PR you are asked to review, other people's too." : "No Jenkins job is set yet, so reviews run here."}</p>
        <label class="field">Jenkins job
          <input bind:value={f.jenkins_review_job} placeholder={ken?.job ? `${ken.job} (from the environment)` : 'JENKINS_REVIEW_JOB, else e.g. https://jenkins.example.com/job/code-review'} autocomplete="off" />
        </label>
        <label class="field">Jenkins user
          <input bind:value={f.jenkins_user} placeholder={ken?.user ? `${ken.user} (from the environment)` : 'JENKINS_USER, else your Jenkins user id'} autocomplete="off" />
        </label>
        <p class="muted small">Its API token: <code>JENKINS_TOKEN</code> in the environment ({ken?.token_set ? 'set' : 'not set'}). awak stores no Jenkins secret. A job and user here are used instead of the environment's.</p>
        <label class="field">Its parameters
          <input bind:value={f.jenkins_review_params} placeholder={'PR_URL={pr_url}; HEAD_SHA={head}'} autocomplete="off" />
        </label>
        <p class="muted small">NAME=value, separated by semicolons. awak fills in {'{pr_url}, {repo}, {number}, {base}, {head}, {model}, {effort}, {own} and {others}'} (the last two: true for your own pull requests, and for other people's). awak's docs have a ready job.</p>
        <label class="field">Run log (optional)
          <input bind:value={f.jenkins_run_log} placeholder="e.g. git@github.com:acme/runs.git log" autocomplete="off" />
        </label>
        <p class="muted small">A repository and a branch: an empty commit there for each run awak starts, with its parameters. A log that cannot be written does not stop the review.</p>
        <label class="field">Model on Jenkins
          <input bind:value={f.jenkins_review_model} placeholder="the job's own, e.g. opus or sonnet" list="models" />
        </label>
        <label class="field">Effort on Jenkins
          <select bind:value={f.jenkins_review_effort}>
            <option value="">The job's own</option><option value="low">Low</option><option value="medium">Medium</option><option value="high">High</option>
          </select>
        </label>
        <p class="muted small">Save before you test. The test also reads the environment again.</p>
        <div class="row"><button type="button" class="small" onclick={jenkinsTest} disabled={jenkinsTesting}>{jenkinsTesting ? 'Testing…' : 'Test connection'}</button>{#if jenkinsResult}<span class="small" class:ok={jenkinsResult.ok} class:bad={!jenkinsResult.ok}>{jenkinsResult.text}</span>{/if}</div>
      {/if}
    </section>
    {/if}

    {#if tab === 'speed'}
    <section class="card">
      <h3>Speed and tokens</h3>
      <p class="muted small">Applies to chats started from now on.</p>
      <div class="fields">
        <label class="field">Model for new work
          <input bind:value={f.model} placeholder="e.g. claude-opus-5-6" list="models" />
        </label>
        <label class="field">Effort
          <EffortSelect bind:value={f.effort} none="Claude Code's default" />
        </label>
        <label class="field">Effort for jobs
          <EffortSelect bind:value={f.crew_worker_effort} none="Same as other chats" />
        </label>
        <label class="field">Model for jobs
          <input bind:value={f.crew_worker_model} placeholder="the crew member's model" list="models" />
        </label>
        <label class="field">End idle sessions after (minutes; 0 = never)
          <input type="number" min="0" bind:value={f.idle_stop_minutes} />
        </label>
      </div>
      <p class="muted small">Higher effort thinks longer and uses more of the plan. A chat (⋯) or a job can have its own. For Claude and Antigravity; Codex has its own setting.</p>
      <div class="row2">
        <label class="field">Compact a chat before the next message when its context is over
          <select bind:value={f.compact_at_tokens}>
            <option value={0}>Never (Claude's own limit only)</option>
            {#each [80000, 120000, 150000, 200000] as t}<option value={t}>{t / 1000}k tokens</option>{/each}
            {#if ![0, 80000, 120000, 150000, 200000].includes(Number(f.compact_at_tokens))}<option value={f.compact_at_tokens}>{Math.round(f.compact_at_tokens / 1000)}k tokens</option>{/if}
          </select>
        </label>
      </div>
      <label class="field daybudget">Budget for all of awak in a day
        <span class="row"><input value={dayText} oninput={(e) => dayInput(e.currentTarget.value)} placeholder="none" aria-label="Day budget" /><span class="muted small">{dayParsed instanceof Error ? 'say $10, or 20M tokens' : dayParsed == null ? 'none' : `${usd(dayParsed)} (≈ ${Math.round(dayParsed / (s.forecasts?.rate ?? 0.7e-6) / 1e5) / 10}M tokens)`}</span></span>
      </label>
      <p class="muted small">At API prices ($10) or in tokens (20M). Reached, work pauses instead of going over: a turn under way finishes, nothing new starts until you raise it or let it go on. Jobs and crew members have budgets of their own.</p>
      <label class="check"><input type="checkbox" bind:checked={f.budget_resume_next_day} />{@render opt('Go on at midnight', 'Work paused by a day budget goes on by itself when the day\'s budget is fresh.')}</label>
      <label class="field">Warn when a week may run out this many hours or more before it resets (0 for never)
        <input type="number" min="0" bind:value={f.forecast_warn_hours} />
      </label>
      <label class="check"><input type="checkbox" bind:checked={f.auto_switch_account} />{@render opt('Switch account at a usage limit', 'The chat moves to the account with the most plan left and carries on.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.compact_on_switch} />{@render opt('Compact before a chat moves to another account', 'The new account starts from the summary.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.keep_free} />{@render opt('Keep agents free', 'Long or possibly hanging shell work (builds, tests, deploys, waiting) runs in the background or a sub-agent, so they can still answer you.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.auto_approve_readonly} />{@render opt('Allow read-only commands without asking', 'ls, cat, grep, git log/status/diff, gh pr view… For accounts that ask before every command; anything that writes still asks.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.rag} />{@render opt('Search tool for agents', 'Over their folder and your knowledge folders, so they read less to find things. With it, a map of the project (find a function, a file\'s outline, who uses what), built without AI.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.project_brief} />{@render opt('Project brief at chat start', 'A short summary of the repository (commands, main folders, recent changes), made without AI, so agents do not explore it again in every chat.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.remote_control} />{@render opt('Remote Control for terminal chats', 'They show in the Claude app (Code) on your phone and at claude.ai/code.')}</label>
      <div><button type="button" class="small" onclick={() => go({ k: 'knowledge' })}>Knowledge folders…</button></div>
    </section>
    {/if}

    {#if tab === 'chat'}
    <section class="card">
      <h3>Slack and Teams</h3>
      <p class="muted small">Teams through the Chrome extension, Slack through its connector.</p>
      <label class="check"><input type="checkbox" bind:checked={f.background_browser} />{@render opt('Read Teams with the Chrome extension', 'The awak for Teams extension keeps a pinned Teams tab of its own in your Chrome, with your sign-in, and does there what awak asks (no tokens for looking). It talks to the awak on the same computer as that Chrome.')}</label>
      {#if ext}
        <div class="row sub"><span class="small" style="color: var({ext.connected && ext.outdated ? '--orange' : ext.connected ? '--green' : ext.connecting ? '--blue' : '--orange'})">● {ext.connected && ext.outdated ? 'Extension out of date: reload it in chrome://extensions' : ext.connected ? 'Extension connected' : ext.connecting ? 'Extension connecting…' : 'Extension not connected'}</span>{#if ext.note}<span class="small muted">{ext.note}</span>{/if}</div>
      {/if}
      <div class="row sub"><a class="small" href="https://awak.sh/awak-teams-extension.zip" download>Download the extension</a><span class="small muted">Unzip, then in Chrome: chrome://extensions → Developer mode → Load unpacked. Paste awak's token in its options.</span></div>
      <label class="field sub">Extension folder <input bind:value={f.teams_extension_dir} placeholder={extDir || '~/Downloads/awak-teams-extension'} /></label>
      <div class="row sub"><button type="button" class="small" disabled={syncing} onclick={syncExt}>{syncing ? 'Syncing…' : 'Sync now'}</button><span class="small muted">Point Chrome's Load unpacked at this folder; awak keeps it up to date.{extDir ? ` Now: ${extDir}` : ''}</span></div>
      <label class="check"><input type="checkbox" bind:checked={f.review_inbox} />{@render opt('Auto review', 'PRs you are asked to review in Slack or Teams start in Reviews and answer in that thread.')}</label>
      <div class="row sub"><span class="muted small">Check Slack and Teams every</span><input class="time" type="number" min="2" bind:value={f.review_inbox_minutes} aria-label="Check Slack and Teams every (minutes)" /><span class="muted small">minutes</span></div>
      <div class="row sub"><span class="muted small">A review's thread, while it waits for fixes, every</span><input class="time" type="number" min="0" bind:value={f.review_thread_minutes} aria-label="Check a review's thread every (minutes; 0 = never)" /><span class="muted small">minutes (0: never)</span></div>
      <label class="check"><input type="checkbox" bind:checked={f.inbox_remote_control} />{@render opt('Inbox on your phone (Remote Control)', 'Talk to the inbox chat from the Claude app on your phone: ask what came in, or have it add or steer jobs.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.slack_with_teams} />{@render opt('Check Slack together with Teams', 'Each time Teams is checked, Slack is too, through its connector (a short Claude turn each time).')}</label>
      {#if !f.slack_with_teams}<div class="row sub"><span class="muted small">Slack, through its connector, every</span><input class="time" type="number" min="0" bind:value={f.slack_minutes} aria-label="Check Slack every (minutes; 0 = only when Teams has something new)" /><span class="muted small">minutes (0: only when Teams has something new)</span></div>{/if}
      <label class="check"><input type="checkbox" bind:checked={f.chrome_in_chats} />{@render opt('Claude in Chrome in every chat', 'Browser control in your own Chrome (with its extension). Review chats always have it.')}</label>
    </section>
    {/if}

    {#if tab === 'jira'}
    <section class="card">
      <h3>Reading tickets</h3>
      <p class="muted small">Ticket keys and Jira links in a chat open beside it, read with your own Jira credentials.</p>
      <div class="row"><span class="muted small" id="jira-site">Site</span><input bind:value={f.jira_site} aria-labelledby="jira-site" placeholder="JIRA_URL, else e.g. https://acme.atlassian.net" autocomplete="off" /></div>
      <div class="row"><span class="muted small" id="jira-email">Email</span><input bind:value={f.jira_user} aria-labelledby="jira-email" placeholder="your Jira login email (Cloud)" autocomplete="off" /></div>
      <p class="muted small">Filled in at start from your shell's JIRA_* variables when empty. Used when <code>JIRA_URL</code> isn't set. Leave the site empty to use the Jira site in the link you open.</p>
      <p class="small">From the environment (awak stores no Jira secret)</p>
      <dl class="jenv small">
        {#each [['JIRA_TOKEN', jenv?.token_var, jenv?.token_set ? 'set' : ''], ['JIRA_USER', jenv?.email_var, jenv?.email], ['JIRA_URL', jenv?.url_var, jenv?.url]] as [name, v, shown] (name)}
          <dt>{name}</dt><dd>{#if v}<span class="ok">{shown}</span>{#if v !== name} <span class="muted">(from {v})</span>{/if}{:else}<span class="muted">not set</span>{/if}</dd>
        {/each}
      </dl>
      <p class="muted small">{#if !jenv}Reading them…{:else if jenv.from_shell}Found in your login shell's environment.{:else}<code>JIRA_USER</code> (your login email) makes it Jira Cloud (API token); without it, <code>JIRA_TOKEN</code> is a Server/Data Center personal access token. Export them in ~/.zshrc or ~/.bashrc; awak reads them from your login shell too.{/if}</p>
      <div class="row"><button type="button" class="small jtest" onclick={jiraTest} disabled={jiraTesting}>{jiraTesting ? 'Testing…' : 'Test connection'}</button>{#if jiraResult}<span class="small" class:ok={jiraResult.ok} class:bad={!jiraResult.ok}>{jiraResult.text}</span>{/if}</div>
    </section>
    <section class="card">
      <h3>Jira</h3>
      <p class="muted small">Tickets for crew jobs and the daily review log.</p>
      <div class="row"><span class="muted small" id="jira-project">Project key</span><input class="key" aria-labelledby="jira-project" bind:value={f.jira_project} placeholder="e.g. PROJ" autocomplete="off" /></div>
      <label class="check"><input type="checkbox" bind:checked={f.jira_for_jobs} />{@render opt('A Jira ticket for every crew job', 'Found or created in that project; each job can turn it off.')}</label>
      <label class="check"><input type="checkbox" bind:checked={f.review_log} />{@render opt('Daily work log', 'The day\'s work (pull requests, crew jobs, code reviews, replies) goes in a ticket in that project, marked Done.')}</label>
      <div class="row sub"><span class="muted small">On weekdays at</span><input class="time" bind:value={f.review_log_time} placeholder="17:30" aria-label="Daily work log time, on weekdays" /></div>
      <div class="row sub"><span class="muted small">Labels</span><input bind:value={f.review_log_labels} placeholder="awak-work-log" aria-label="Labels" /><span class="muted small">On every daily ticket, comma separated, so a Jira filter finds them all.</span></div>
    </section>
    {/if}

    {#if tab === 'general'}
    <section class="card">
      <h3>Crew</h3>
      <div class="fields">
        <label class="field">Jobs each crew member runs at once <input type="number" min="1" max="10" bind:value={f.crew_max_subagents} /></label>
        <label class="field">Back/Forward history length (0 hides the buttons) <input type="number" min="0" max="20" bind:value={f.nav_history} /></label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={f.job_worktrees} />{@render opt('A worktree per job', 'Each job in a git repository runs on its own branch, in its own git worktree, so jobs working at once never step on each other or on your checkout. A crew member (their About tab) or a job can say otherwise.')}</label>
    </section>
    <section class="card">
      <h3>Pull requests, issues and tickets</h3>
      <label class="check"><input type="checkbox" bind:checked={f.items_in_browser} />{@render opt('Open pull requests, issues, tickets and Jenkins runs in the browser', 'Off: a click opens them in awak, beside the chat. Right-clicking a link offers both.')}</label>
    </section>
    <section class="card">
      <h3>Updates</h3>
      <p class="muted small">Release channel: which versions the update button under the sidebar offers.</p>
      <label class="check"><input type="radio" name="update_channel" value="stable" bind:group={f.update_channel} />{@render opt('Stable', 'Released versions only.')}</label>
      <label class="check"><input type="radio" name="update_channel" value="beta" bind:group={f.update_channel} />{@render opt('Beta', 'Early versions, may have bugs. Back to Stable: you stay on your version until a newer stable one is out (never an older one).')}</label>
    </section>
    {/if}
    {#if tab === 'plugins'}
      <PluginsSettings />
    {/if}
    {#if tab === 'backup'}
    <section class="card">
      <h3>Backup</h3>
      <p class="muted small">To move to another computer: chats, crew memory, settings, and the Claude accounts' sessions and memory (not their sign-in). Made on the machine awak runs on ({s.host}).</p>
      <label class="field">Automatic backups to <input bind:value={f.backup_folder} placeholder="a folder, e.g. a synced one" /></label>
      <div class="row sub"><span class="muted small">every</span><input class="time" type="number" min="0" bind:value={f.backup_hours} aria-label="Back up every (hours; 0 = never)" /><span class="muted small">hours (0: never; the last 7 are kept)</span></div>
      <div class="row sub">
        <button type="button" class="small" disabled={backingUp} onclick={backupNow}>{backingUp ? 'Backing up…' : 'Back up now'}</button>
      </div>
      <p class="muted small">Restore a backup made elsewhere: its file on {s.host || 'the machine awak runs on'}. awak starts again and restores it first; what is here now is replaced.</p>
      <div class="row sub">
        <input class="grow" bind:value={restorePath} placeholder="~/Backups/awak-backup-….tar.gz" aria-label="Backup file to restore" />
        <button type="button" class="small danger" disabled={!restorePath.trim() || restoring} onclick={restoreNow}>{restoring ? 'Restarting…' : 'Restore and restart'}</button>
      </div>
    </section>
    {/if}
    <datalist id="models"><option value="opus"></option><option value="claude-opus-5-6"></option><option value="sonnet"></option><option value="haiku"></option></datalist>

    <div class="row">
      <button class="primary">Save</button>
      <button type="button" class="ghost" onclick={reset} title="Fills in the defaults (accounts and knowledge folders are kept); Save keeps them">Reset to defaults</button>
      {#if saved}<span class="muted" role="status">Saved.</span>{:else if resetDone && dirty}<span class="muted">Defaults filled in: they take effect when you save.</span>{/if}
    </div>
  </form>
</div>

<style>
  .jenv { display: grid; grid-template-columns: 110px 1fr; gap: 3px 8px; margin: 0 0 0 4px; }
  .jenv dd { margin: 0; }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    border-bottom: 1px solid var(--border);
    padding-bottom: 8px;
  }
  .iconbtn {
    min-width: 32px;
    min-height: 32px;
    padding: 0;
  }
  .unsaved {
    position: sticky;
    top: 0;
    z-index: 5;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin: 8px 16px;
    padding: 10px 14px;
    border: 1px solid var(--orange);
    border-radius: 8px;
    background: var(--panel2);
  }
  .unsaved span {
    flex: 1 1 200px;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .between {
    justify-content: space-between;
    flex-wrap: nowrap;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .acctbox {
    display: grid;
    gap: 10px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    gap: 6px 10px;
    align-items: center;
  }
  .who .name {
    width: 170px;
  }
  .email {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .act {
    display: flex;
    gap: 4px;
  }
  .set,
  .plan {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 10px 12px;
  }
  .plan {
    grid-template-columns: repeat(auto-fit, minmax(250px, 1fr));
  }
  .set .field > * {
    width: 100%;
    min-width: 0;
  }
  .fixed {
    padding: 7px 0;
  }
  .used {
    color: var(--fg);
  }
  h3.sub {
    margin-top: 18px;
    padding-left: 0;
  }
  .codexlogin .code {
    font-size: 15px;
    font-weight: 600;
    letter-spacing: 0.05em;
  }
  .forecast.warn,
  p.warn {
    color: var(--orange);
  }
  .daybudget .row input {
    width: 140px;
  }
  .note2 {
    display: block;
    font-size: var(--fs-sm);
    color: var(--muted);
    font-weight: normal;
  }
  .sub {
    padding-left: 26px;
  }
  .key {
    width: 9em;
  }
  .ok {
    color: var(--green);
  }
  .bad {
    color: var(--orange);
  }
  .check {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    font-size: 14px;
  }
  .check input {
    min-height: 0;
    margin-top: 3px;
  }
  .note {
    margin: 0;
    font-size: 13px;
    color: var(--orange);
  }
  .top-gap {
    border-top: 1px solid var(--border);
    padding-top: 10px;
  }
  .time { width: 4.5em; padding: 2px 6px; }
  .cap { white-space: nowrap; }
  .cap input { width: 4.2em; padding: 2px 4px; }
  .order { list-style: none; margin: 0; padding: 0; max-width: 320px; }
  .order li { display: flex; gap: 4px; align-items: center; }
</style>
