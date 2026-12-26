<script lang="ts">
  import { agentName, api, s, toast, toolLabel, type Ws } from './store.svelte'
  import { md, questionHtml, toolSummary } from './format'
  import { ticketKeys } from './outputs'

  // site: the chat's Jira site, for ticket keys in a question.
  let { ws, req, open, decision, site = null }: { ws: Ws; req: any; open: boolean; decision?: string; site?: string | null } = $props()
  /** The tickets in a question and its options (an option is a button, not
   * a link): shown as chips that open them. */
  function ticketsOf(q: any): string[] {
    if (!site) return []
    const texts = [q.question ?? '', ...(q.options ?? []).flatMap((o: any) => [o.label ?? '', o.description ?? ''])]
    return [...new Set(texts.flatMap((t: string) => ticketKeys(t).map((k) => k.key)))]
  }
  /** "Claude", "Codex" or "Antigravity": the agent asking. */
  const who = $derived(agentName(ws.account))
  let busy = $state(false)
  let denying = $state(false)
  let reason = $state('')
  // Per question: picked option labels and typed text.
  let picked: Record<string, string[]> = $state({})
  let typed: Record<string, string> = $state({})

  const questions: any[] = $derived(req.tool_name === 'AskUserQuestion' ? (req.input?.questions ?? []) : [])
  // The chat's pull request links, so "repo#123" in a question opens its PR.
  const known: string[] = $derived.by(() => {
    if (!questions.length) return []
    const seen = new Set<string>()
    for (const e of s.events[ws.id] ?? []) for (const u of JSON.stringify(e).match(/https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+/g) ?? []) seen.add(u)
    return [...seen]
  })
  /** What awak would remember for good here (its own rules; some accounts
   * ignore Claude's saved ones). */
  const rules: string[] = $derived(Array.isArray(req.awak_rules) ? req.awak_rules : [])
  const canAlways = $derived(rules.length > 0 || (Array.isArray(req.permission_suggestions) && req.permission_suggestions.length > 0))
  const alwaysLabel = $derived(rules.length ? `Always allow ${rules.map((r) => r.replace(/^Bash:/, '')).join(', ')} here` : 'Always allow')

  function answerOf(q: any): string {
    const parts = [...(picked[q.question] ?? [])]
    const t = (typed[q.question] ?? '').trim()
    if (t) parts.push(t)
    return parts.join(', ')
  }
  const complete = $derived(questions.every((q) => answerOf(q) !== ''))

  function pick(q: any, label: string) {
    const cur = picked[q.question] ?? []
    if (q.multiSelect) picked[q.question] = cur.includes(label) ? cur.filter((x) => x !== label) : [...cur, label]
    else {
      picked[q.question] = cur.includes(label) ? [] : [label]
      typed[q.question] = ''
    }
  }

  async function answer(d: 'allow' | 'always' | 'deny', input?: any) {
    busy = true
    try {
      await api('POST', `/api/workspaces/${ws.id}/perm`, {
        request_id: req.request_id,
        decision: d,
        message: d === 'deny' ? reason.trim() || undefined : undefined,
        input,
      })
    } catch (e: any) {
      toast({ ws: null, title: "Couldn't send your answer", body: e.message })
    } finally {
      busy = false
    }
  }

  function submitAnswers() {
    const answers: Record<string, string> = {}
    for (const q of questions) answers[q.question] = answerOf(q)
    answer('allow', { ...req.input, answers })
  }
</script>

<div class="perm" class:open role="region" aria-label={req.tool_name === 'AskUserQuestion' ? 'Question' : req.tool_name === 'ExitPlanMode' ? 'Plan' : 'Permission request'}>
  <div class="head">
    {#if req.tool_name === 'AskUserQuestion'}
      <b>{who} has a question</b>
    {:else if req.tool_name === 'ExitPlanMode'}
      <b>{who}'s plan</b>
    {:else}
      <b title={req.tool_name}>Allow {toolLabel(req.tool_name)}?</b> <span class="desc">{req.description ?? ''}</span>
    {/if}
    {#if decision}<span class="decision {decision}">{decision === 'deny' ? 'denied' : 'allowed'}</span>{/if}
  </div>

  {#if questions.length}
    {#each questions as q}
      <div class="q">
        {#if q.header}<span class="chip">{q.header}</span>{/if}
        <div class="qt">{@html questionHtml(q.question ?? '', known, site)}</div>
        {#if ticketsOf(q).length}
          <div class="tickets"><span class="muted">Tickets</span>{#each ticketsOf(q) as k, n (k)}{#if n}<span class="muted">·</span>{/if}<a class="tchip" href="{site}/browse/{k}" target="_blank" rel="noopener noreferrer">{k}</a>{/each}</div>
        {/if}
        {#if q.multiSelect}<div class="hint">Pick any that apply.</div>{/if}
        <div class="opts">
          {#each q.options ?? [] as o}
            <button class="opt" class:chosen={(picked[q.question] ?? []).includes(o.label)} aria-pressed={(picked[q.question] ?? []).includes(o.label)} disabled={!open} onclick={() => pick(q, o.label)}>
              <b>{o.label}</b>
              {#if o.description}<span>{o.description}</span>{/if}
            </button>
          {/each}
        </div>
        {#if open}
          <input placeholder="Or type your own answer" aria-label="Or type your own answer" bind:value={typed[q.question]}
            oninput={() => { if (!q.multiSelect && typed[q.question]?.trim()) picked[q.question] = [] }} />
        {/if}
      </div>
    {/each}
  {:else if req.tool_name === 'ExitPlanMode'}
    <div class="md">{@html md(req.input?.plan ?? '')}</div>
  {:else}
    <pre>{req.tool_name === 'Bash' || req.tool_name === 'Write' || req.tool_name === 'Edit' || req.tool_name === 'Read'
        ? toolSummary({ name: req.tool_name, input: req.input })
        : JSON.stringify(req.input, null, 2)}</pre>
  {/if}

  {#if open}
    <div class="actions">
      {#if denying}
        <input class="grow" placeholder={`Tell ${who} why, or what to do instead (optional)`} aria-label={`Tell ${who} why, or what to do instead (optional)`} bind:value={reason} />
        <button class="danger" disabled={busy} onclick={() => answer('deny')}>Deny</button>
        <button disabled={busy} onclick={() => (denying = false)}>Cancel</button>
      {:else if questions.length}
        <button class="primary" disabled={busy || !complete} onclick={submitAnswers}>Answer</button>
      {:else}
        <button class="primary" disabled={busy} onclick={() => answer('allow')}>
          {req.tool_name === 'ExitPlanMode' ? 'Approve plan' : 'Allow'}
        </button>
        {#if canAlways}<button disabled={busy} onclick={() => answer('always')}>{alwaysLabel}</button>{/if}
      {/if}
      {#if !denying}<button class="danger" disabled={busy} onclick={() => (denying = true)}>{questions.length ? 'Skip' : 'Deny'}</button>{/if}
    </div>
  {/if}
</div>

<style>
  .tickets { display: flex; flex-wrap: wrap; gap: 6px; align-items: center; font-size: var(--fs-sm); margin: 2px 0 6px; }
  .tchip { color: var(--blue); text-decoration: none; }
  .tchip:hover { text-decoration: underline; }
  .perm {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    padding: 10px 12px;
    background: var(--panel);
  }
  .perm.open {
    border-color: var(--orange);
  }
  .head {
    display: flex;
    gap: 8px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  .desc {
    color: var(--muted);
    font-size: 13px;
  }
  .decision {
    margin-left: auto;
    font-size: var(--fs-xs);
    color: var(--green);
  }
  .decision.deny {
    color: var(--red);
  }
  pre {
    margin: 8px 0 0;
    font-size: var(--fs-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 240px;
    overflow: auto;
  }
  .q {
    margin-top: 8px;
  }
  .opts {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 6px;
  }
  .qt {
    margin: 4px 0;
    font-weight: 600;
  }
  .hint {
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .opts {
    flex-direction: column;
  }
  .opt {
    text-align: left;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .opt span {
    font-size: var(--fs-sm);
    color: var(--muted);
  }
  .q input {
    width: 100%;
    margin-top: 6px;
  }
  .chosen {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent) inset;
  }
  .chosen b {
    color: var(--accent);
  }
  .actions {
    display: flex;
    gap: 8px;
    margin-top: 10px;
    flex-wrap: wrap;
  }
</style>
