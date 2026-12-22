<script lang="ts">
  import { api, confirmAsk, run, s, viewWs, type Schedule } from './store.svelte'
  import TopBar from './TopBar.svelte'

  const blank = () => ({ id: null as string | null, name: '', cron: '0 9 * * 1-5', workspace: viewWs(s.view) ?? s.workspaces.find((w) => !w.oneshot && !w.job)?.id ?? '', prompt: '', enabled: true })
  let form = $state(blank())
  let error = $state('')

  const wsName = (id: string) => s.workspaces.find((w) => w.id === id)?.name ?? id
  const when = (t: string | null) => (t ? new Date(t).toLocaleString() : '—')

  async function save(e: Event) {
    e.preventDefault()
    error = ''
    try {
      await api('POST', '/api/schedules', form)
      form = blank()
    } catch (err: any) {
      error = err.message
    }
  }

  function edit(x: Schedule) {
    form = { id: x.id, name: x.name, cron: x.cron, workspace: x.workspace, prompt: x.prompt, enabled: x.enabled }
  }

  async function toggle(x: Schedule) {
    await run(api('POST', '/api/schedules', { ...x, enabled: !x.enabled }), x.enabled ? "Couldn't pause the schedule" : "Couldn't resume the schedule")
  }

  async function remove(x: Schedule) {
    const ok = await confirmAsk({ title: `Delete schedule “${x.name}”?`, body: 'It stops sending its prompt.', confirm: 'Delete', cancel: 'Keep', danger: true })
    if (ok) await run(api('DELETE', `/api/schedules/${x.id}`), "Couldn't delete the schedule")
  }
</script>

<TopBar title="Scheduled prompts" />
<div class="page">
<div class="page-body">

  {#each s.schedules as x (x.id)}
    <div class="sched" class:off={!x.enabled}>
      <div class="row">
        <b>{x.name}</b>
        <code>{x.cron}</code>
        <span>→ {wsName(x.workspace)}</span>
        <span class="grow"></span>
        <button class="small" onclick={() => toggle(x)}>{x.enabled ? 'Pause' : 'Resume'}</button>
        <button class="small" onclick={() => edit(x)}>Edit</button>
        <button class="small danger" onclick={() => remove(x)}>Delete</button>
      </div>
      <div class="prompt">{x.prompt}</div>
      <div class="times">next {when(x.next_run)} · last {when(x.last_run)}{x.last_error ? ' · ' + x.last_error : ''}</div>
    </div>
  {:else}
    <p class="muted">No schedules yet. A schedule sends a prompt to a chat at set times; add one below.</p>
  {/each}

  <form onsubmit={save}>
    <h3>{form.id ? 'Edit schedule' : 'New schedule'}</h3>
    <div class="grid">
      <label>Name <input bind:value={form.name} required placeholder="morning check" /></label>
      <label>Cron (server time) <input bind:value={form.cron} required aria-describedby="cron-hint" /><span class="hint" id="cron-hint">e.g. 0 9 * * 1-5 = 9:00 on weekdays</span></label>
    </div>
    <label>Chat
      <select bind:value={form.workspace} required>
        {#each s.workspaces.filter((w) => !w.oneshot && !w.job) as w}<option value={w.id}>{w.name}</option>{/each}
      </select>
    </label>
    <label>Prompt <textarea bind:value={form.prompt} rows="3" required></textarea></label>
    <p class="muted">Examples: <code>0 9 * * 1-5</code> weekdays 09:00 · <code>*/30 * * * *</code> every 30 minutes · <code>0 2 * * *</code> daily 02:00</p>
    {#if error}<p class="err">{error}</p>{/if}
    <div class="row">
      <button class="primary">{form.id ? 'Save' : 'Add schedule'}</button>
      {#if form.id}<button type="button" onclick={() => (form = blank())}>Cancel</button>{/if}
    </div>
  </form>
</div>
</div>

<style>
  h3 {
    margin: 0;
  }
  .sched {
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 10px 12px;
    background: var(--panel);
  }
  .sched.off {
    opacity: 0.6;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .prompt {
    margin: 6px 0;
    white-space: pre-wrap;
  }
  .times,
  .muted {
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 10px;
    border-top: 1px solid var(--border);
    padding-top: 12px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    color: var(--muted);
  }
  .hint {
    font-size: var(--fs-xs);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 200px), 1fr));
    gap: 12px;
  }
  .err {
    color: var(--red);
  }
</style>
