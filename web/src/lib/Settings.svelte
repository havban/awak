<script lang="ts">
  import { onMount } from 'svelte'
  import { api, run, s, toast, type Settings } from './store.svelte'
  import TopBar from './TopBar.svelte'
  import * as push from './push'
  import AccountSelect from './AccountSelect.svelte'
  import { go, type Account } from './store.svelte'
  /** Chrome profiles the background browser can copy. */
  let chromeProfiles = $state<{ dir: string; name: string; user: string }[]>([])
  onMount(() => { api<any>('POST', '/api/browser/profiles', {}).then((r) => (chromeProfiles = r ?? [])).catch(() => {}) })

  let status: Record<string, { logged_in: boolean; email: string | null; expires: string | null } | 'checking'> = $state({})

  async function check(id: string) {
    status[id] = 'checking'
    const r = await run(api('POST', `/api/accounts/${id}/status`))
    if (r) status[id] = r
    else delete status[id]
  }
  onMount(() => s.accounts.forEach((a) => check(a.id)))

  function addAccount() {
    f.accounts = [...f.accounts, { id: '', name: '', config_dir: '' }]
  }
  function removeAccount(a: Account) {
    if (confirm(`Remove ${a.name || 'this account'} from awak? Its config folder and login are kept on the server.`))
      f.accounts = f.accounts.filter((x) => x !== a)
  }
  async function signIn(id: string) {
    const w = await run(api('POST', `/api/accounts/${id}/login`))
    if (w) go({ k: 'ws', id: w.id })
  }
  const pct = (id: string, k: 'five_hour' | 'seven_day') => {
    const u = s.usages[id]?.[k]
    // A window past its reset is empty again.
    return u ? `${u[1] > 0 && u[1] * 1000 <= Date.now() ? 0 : Math.round(u[0] * 100)}%` : '–'
  }

  let f: Settings = $state({ ...s.settings! })
  let saved = $state(false)
  let pushOn = $state(false)
  let pushBusy = $state(false)
  const why = push.blocker()

  onMount(async () => {
    pushOn = !!(await push.current().catch(() => null))
  })

  async function save(e: Event) {
    e.preventDefault()
    const r = await run(api<Settings>('PUT', '/api/settings', { ...f, crew_max_subagents: Number(f.crew_max_subagents), idle_stop_minutes: Number(f.idle_stop_minutes), compact_at_tokens: Number(f.compact_at_tokens) }))
    if (r) {
      // Accounts got ids and folders on the server; reload them.
      const st = await api('POST', '/api/state')
      s.accounts = st.accounts
      s.accounts.forEach((a) => status[a.id] ?? check(a.id))
      s.settings = r
      f = { ...r }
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
      toast({ ws: null, title: 'Notifications', body: e.message })
    } finally {
      pushBusy = false
    }
  }

  /** Back to the defaults; accounts and knowledge folders are kept. */
  function reset() {
    if (!s.defaults) return
    f = { ...s.defaults, accounts: f.accounts, knowledge: f.knowledge }
  }

  async function signOut() {
    await push.disable().catch(() => {})
    await api('POST', '/api/logout').catch(() => {})
    location.reload()
  }
</script>

<TopBar title="Settings" sub={`awak ${s.version} on ${s.host}`} />
<div class="page">
  <form class="page-body" onsubmit={save}>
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
      {#if pushOn}<button type="button" class="small" onclick={() => run(api('POST', '/api/push/test'))}>Send a test notification</button>{/if}
      <div class="row between top-gap">
        <span class="muted small">Signed in on this device.</span>
        <button type="button" class="danger small" onclick={signOut}>Sign out</button>
      </div>
    </section>

    <section class="card">
      <h3>Claude accounts</h3>
      {#snippet capBox(id: string)}
        <label class="cap small" title="Use up to this much of its 5-hour window. Past it, chats move to another account (compacting here first), and nothing new starts on it.">
          <input type="number" min="1" max="100" placeholder="100" value={f.account_caps?.[id] ?? ''}
            oninput={(e) => {
              const n = Number(e.currentTarget.value)
              const caps = { ...(f.account_caps ?? {}) }
              if (n >= 1 && n < 100) caps[id] = Math.round(n)
              else delete caps[id]
              f.account_caps = caps
            }} />% cap
        </label>
      {/snippet}
      <p class="muted small">Each account signs in with its own config folder on the server (<code>CLAUDE_CONFIG_DIR</code>), so several plans work side by side. “Auto” starts new work on the account with the most plan left.</p>
      {#each s.accounts.filter((a) => a.id === 'default') as a}
        {@const st = status[a.id]}
        <div class="acct">
          <div class="grow"><b>Default</b> <span class="muted small">~/.claude</span></div>
          <span class="muted small">5 h {pct(a.id, 'five_hour')} · week {pct(a.id, 'seven_day')}</span>
          {@render capBox(a.id)}
          {#if st === 'checking'}<span class="muted small">checking…</span>
          {:else if st}<span class="small" class:ok={st.logged_in} class:bad={!st.logged_in}>{st.logged_in ? (st.email ?? 'signed in') : 'not signed in'}</span>{/if}
          {#if st && st !== 'checking' && !st.logged_in}<button type="button" class="small primary" onclick={() => signIn(a.id)}>Sign in</button>{/if}
        </div>
      {/each}
      {#each f.accounts as a}
        {@const saved = s.accounts.find((x) => x.id && x.id === a.id)}
        {@const st = saved ? status[saved.id] : undefined}
        <div class="acct">
          <input class="name" bind:value={a.name} placeholder="Name, e.g. Work" />
          <input class="grow" bind:value={a.config_dir} placeholder={`~/.claude-${(a.name || 'name').toLowerCase().replace(/[^a-z0-9]+/g, '-')}`} />
          {#if saved}
            <span class="muted small">5 h {pct(saved.id, 'five_hour')}</span>
            {@render capBox(saved.id)}
            {#if st === 'checking'}<span class="muted small">checking…</span>
            {:else if st}<span class="small" class:ok={st.logged_in} class:bad={!st.logged_in}>{st.logged_in ? (st.email ?? 'signed in') : 'not signed in'}</span>{/if}
            <button type="button" class="small" onclick={() => signIn(saved.id)}>{st && st !== 'checking' && st.logged_in ? 'Open' : 'Sign in'}</button>
          {:else}
            <span class="muted small">save first</span>
          {/if}
          <button type="button" class="small ghost danger" onclick={() => removeAccount(a)}>✕</button>
        </div>
      {/each}
      <div><button type="button" class="small" onclick={addAccount}>+ Add account</button></div>
      <p class="muted small">Sign in opens Claude in a terminal: follow it, type <code>/login</code> if asked, open the link, paste the code back, then close it.</p>
      <div class="fields">
        <AccountSelect bind:value={f.account} label="New workspaces and crew use" />
        <label class="field">Quick prompts use
          <select bind:value={f.quick_account}>
            <option value="auto">Auto</option>
            {#each s.accounts as a}<option value={a.id}>{a.name}</option>{/each}
          </select>
        </label>
        <label class="field">Reviews use (where Slack/Teams is signed in)
          <select bind:value={f.review_account}>
            <option value="">Same as new workspaces</option>
            <option value="auto">Auto</option>
            {#each s.accounts as a}<option value={a.id}>{a.name}</option>{/each}
          </select>
        </label>
      </div>
    </section>

    <section class="card">
      <h3>Speed and tokens</h3>
      <div class="fields">
        <label class="field">Model for crew sub-agents (jobs)
          <input bind:value={f.crew_worker_model} placeholder="the crew member's model" list="models" />
        </label>
        <label class="field">Stop idle Claude processes after (minutes, 0 for never)
          <input type="number" min="0" bind:value={f.idle_stop_minutes} />
        </label>
      </div>
      <div class="row2">
        <label class="field">Compact a chat before the next message when its context is over
          <select bind:value={f.compact_at_tokens}>
            <option value={0}>Never (Claude's own limit only)</option>
            {#each [80000, 120000, 150000, 200000] as t}<option value={t}>{t / 1000}k tokens</option>{/each}
            {#if ![0, 80000, 120000, 150000, 200000].includes(Number(f.compact_at_tokens))}<option value={f.compact_at_tokens}>{Math.round(f.compact_at_tokens / 1000)}k tokens</option>{/if}
          </select>
        </label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={f.compact_on_switch} /> <span>Compact before a chat moves to another account, so the new account starts from the summary</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.auto_switch_account} /> <span><b>Switch account on a usage limit</b>: the chat moves to the account with the most plan left and carries on</span></label>
      <div class="row">
        <label>Jira project <input bind:value={f.jira_project} placeholder="its key, e.g. PROJ" autocomplete="off" /></label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={f.jira_for_jobs} /> <span><b>A Jira ticket for every crew job</b>: the sub-agent finds the job's ticket in that project, or creates one (each job can turn it off)</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.review_log} /> <span><b>Daily review log</b>: on weekdays at <input class="time" bind:value={f.review_log_time} placeholder="17:30" />, the day's code reviews (Reviews section) go in a Jira ticket in that project, marked Done; a skipped day's go in the next</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.review_inbox} /> <span><b>Review requests</b>: every <input class="time" type="number" min="5" bind:value={f.review_inbox_minutes} /> minutes, look in Slack and Teams for PRs you are asked to review, and start each in Reviews (answering in that thread)</span></label>
      <label>Where to look (optional) <input bind:value={f.review_inbox_where} placeholder="e.g. Slack DMs and #code-review, Teams chats" autocomplete="off" /></label>
      <label class="check"><span><b>Review threads</b>: while a review waits for fixes, its chat reads the review's Slack or Teams thread every <input class="time" type="number" min="0" bind:value={f.review_thread_minutes} /> minutes and acts on what is new (0: never)</span></label>
      <div class="row">
        <label class="check"><input type="checkbox" bind:checked={f.background_browser} /> <span><b>Background browser for reading Teams</b>: agents read it in a hidden Chrome with your sign-ins (a copy of your Chrome profile on the machine awak runs on), not in your Chrome's tabs</span></label>
        <select bind:value={f.background_browser_profile} title="Which Chrome profile it copies (the one signed in to Teams)">
          <option value="">The one I used last</option>
          {#each chromeProfiles as p}<option value={p.dir}>{p.name}{p.user ? ` (${p.user})` : ''}</option>{/each}
        </select>
        <button type="button" class="small" onclick={async () => { const r = await run(api<any>('POST', '/api/browser/refresh', {})); if (r) toast({ ws: null, title: 'Background browser', body: `Copied your Chrome profile (${r.mb} MB): it has your current sign-ins.` }) }}>Refresh sign-ins</button>
      </div>
      <label class="check"><input type="checkbox" bind:checked={f.chrome_in_chats} /> <span><b>Claude in Chrome in every chat</b> (browser control, with the Chrome extension on this machine). Review chats always have it, to post where no Slack or Teams tool is</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.keep_free} /> <span><b>Keep agents free</b>: long or possibly hanging shell work (builds, tests, deploys, waiting, browser control) runs in the background or in a sub-agent, so they can still answer you</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.remote_control} /> <span><b>Remote Control</b> for terminal workspaces: they show in the Claude app (Code) on your phone and at claude.ai/code. A chat can move there with ⋯ → Continue on phone</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.auto_approve_readonly} /> <span>Allow <b>read-only</b> commands without asking (ls, cat, grep, git log/status/diff, gh pr view…). For accounts that ask before every command; anything that writes still asks, and each one shows in the chat as auto-allowed</span></label>
      <label class="check"><input type="checkbox" bind:checked={f.rag} /> <span>Give agents the <b>search</b> tool over their folder and your knowledge folders, so they read less to find things</span></label>
      <p class="muted small">Stopped processes resume their conversation with the next message, so nothing is lost; the memory is free meanwhile. A cheaper sub-agent model (e.g. sonnet or haiku) saves plan usage on routine jobs. Changes apply to Claude processes started from now on.</p>
      <div><button type="button" class="small" onclick={() => go({ k: 'knowledge' })}>Knowledge folders…</button></div>
    </section>

    <section class="card">
      <h3>New workspaces</h3>
      <div class="fields">
        <label class="field">Folder <input bind:value={f.folder} placeholder="the last one used" /></label>
        <label class="field">Model <input bind:value={f.model} placeholder="Claude Code's default" list="models" /></label>
        <label class="field">Permissions
          <select bind:value={f.permission_mode}>{#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}</select>
        </label>
        <label class="field">Interface
          <select bind:value={f.kind}><option value="chat">Chat</option>{#if s.terminal}<option value="terminal">Terminal</option>{/if}</select>
        </label>
      </div>
    </section>

    <section class="card">
      <h3>Quick prompts</h3>
      <div class="fields">
        <label class="field">Folder <input bind:value={f.quick_folder} placeholder="home folder" /></label>
        <label class="field">Model <input bind:value={f.quick_model} placeholder="Claude Code's default" list="models" /></label>
        <label class="field">Permissions
          <select bind:value={f.quick_permission_mode}>{#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}</select>
        </label>
      </div>
    </section>

    <section class="card">
      <h3>Crew</h3>
      <div class="fields">
        <label class="field">Jobs each crew member runs at once <input type="number" min="1" max="10" bind:value={f.crew_max_subagents} /></label>
      </div>
    </section>
    <datalist id="models"><option value="opus"></option><option value="sonnet"></option><option value="haiku"></option></datalist>

    <div class="row">
      <button class="primary">Save</button>
      <button type="button" class="ghost" onclick={reset}>Reset to defaults</button>
      {#if saved}<span class="muted">Saved.</span>{/if}
    </div>
  </form>
</div>

<style>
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
    font-size: 12.5px;
  }
  .acct {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-wrap: wrap;
    border-top: 1px solid var(--border);
    padding-top: 8px;
  }
  .acct .name {
    width: 140px;
  }
  .acct .grow {
    flex: 1;
    min-width: 160px;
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
  .cap input { width: 4.2em; padding: 2px 4px; }
</style>
