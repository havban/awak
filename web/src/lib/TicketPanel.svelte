<script lang="ts">
  // A Jira ticket beside the chat (jira.rs, /api/jira/ticket): its facts,
  // parent, sub-tasks, links and pull requests (each opens in a tab),
  // description and comments, newest last. Read with the server's JIRA_*
  // credentials; without them, says which to set.
  import { api, go, s } from './store.svelte'
  import { md } from './format'
  import { when } from './items'

  let { url }: { url: string } = $props()

  type Rel = { key: string; summary: string; status: string; category: string; relation: string; kind: string }
  type Comment = { author: string; created: string; body: string }
  interface Ticket { key: string; site: string; url: string; summary: string; kind: string; status: string; category: string; priority: string; assignee: string; reporter: string; labels: string[]; fix_versions: string[]; parent: Rel | null; subtasks: Rel[]; links: Rel[]; created: string; updated: string; description: string; comments: Comment[]; comments_total: number; prs: { url: string; name: string; status: string }[] }

  /** Comments shown before "Show all". */
  const SHOWN = 10

  let t = $state<Ticket | null>(null)
  let fail = $state<{ error: string; code?: number } | null>(null)
  let message = $state('')
  let all = $state(false)

  async function load() {
    t = null
    fail = null
    message = ''
    all = false
    try {
      const r: any = await api('POST', '/api/jira/ticket', { url })
      if (r.ticket) t = r.ticket
      else {
        fail = r.fail
        message = r.message
      }
    } catch (e: any) {
      fail = { error: 'other' }
      message = e?.message ?? String(e)
    }
  }
  $effect(() => {
    void url
    load()
  })
  const setup = $derived(!!fail && (fail.error === 'no_token' || fail.error === 'other_site' || (fail.error === 'status' && (fail.code === 401 || fail.code === 403))))
  const site = $derived(url.split('/browse/')[0])
  const shown = $derived(t ? (all ? t.comments : t.comments.slice(-SHOWN)) : [])
  const older = $derived(t ? t.comments_total - shown.length : 0)
  const kind = (pr: string) => pr.replace(/^https:\/\/github\.com\/[\w.-]+\/([\w.-]+)\/pull\/(\d+).*/, '$1#$2')
</script>

{#snippet rel(r: Rel)}
  <a class="rel" href="{site}/browse/{r.key}" target="_blank" rel="noopener noreferrer"><span class="k">{r.key}</span><span class="grow">{r.summary}</span><span class="cat {r.category}">{r.status}</span></a>
{/snippet}

<div class="item">
  <div class="tools">
    <button class="small ghost" onclick={load}>↻ Refresh</button>
    <a class="btnlink small" href={url} target="_blank" rel="noopener noreferrer" data-browser>Open in browser ↗</a>
  </div>
  {#if fail}
    <p class="small" class:warn={setup} class:err={!setup}>{message}</p>
    {#if setup}
      <p class="muted small">awak reads tickets with your own Jira credentials from the environment awak runs in: <code>JIRA_TOKEN</code>, <code>JIRA_USER</code> (your login email, for Jira Cloud) and <code>JIRA_URL</code>. It stores none of them.</p>
      <div class="tools left"><button class="small" onclick={() => { s.settingsTab = 'jira'; go({ k: 'settings' }) }}>Jira settings</button><a class="btnlink small" href={url} target="_blank" rel="noopener noreferrer" data-browser>Open in browser ↗</a></div>
    {/if}
  {:else if !t}
    <p class="muted small">Reading {url.split('/browse/')[1] ?? 'the ticket'} from Jira…</p>
  {:else}
    <div class="head">
      <div class="line">{#if t.kind}<span class="pill">{t.kind}</span>{/if}<b>{t.key}</b>{#if t.status}<span class="pill cat {t.category}">{t.status}</span>{/if}</div>
      <div class="title">{t.summary}</div>
    </div>
    <dl class="facts small">
      {#if t.priority}<dt>Priority</dt><dd>{t.priority}</dd>{/if}
      <dt>Assignee</dt><dd>{t.assignee}</dd>
      {#if t.reporter}<dt>Reporter</dt><dd>{t.reporter}</dd>{/if}
      {#if t.labels.length}<dt>Labels</dt><dd>{#each t.labels as l (l)}<span class="pill lab">{l}</span>{/each}</dd>{/if}
      {#if t.fix_versions.length}<dt>Fix version</dt><dd>{t.fix_versions.join(', ')}</dd>{/if}
      <dt>Updated</dt><dd class="muted">{when(t.updated)} (created {when(t.created)})</dd>
    </dl>
    {#if t.parent}<div class="group"><span class="muted small">Parent{t.parent.kind ? ` · ${t.parent.kind}` : ''}</span>{@render rel(t.parent)}</div>{/if}
    {#if t.subtasks.length}<div class="group"><span class="muted small">Sub-tasks ({t.subtasks.length})</span>{#each t.subtasks as r (r.key)}{@render rel(r)}{/each}</div>{/if}
    {#if t.links.length}
      <div class="group"><span class="muted small">Linked</span>
        {#each t.links as r, i (r.key + r.relation)}{#if i === 0 || t.links[i - 1].relation !== r.relation}<span class="muted small rl">{r.relation}</span>{/if}{@render rel(r)}{/each}
      </div>
    {/if}
    {#if t.prs.length}
      <div class="group"><span class="muted small">Pull requests</span>
        {#each t.prs as p (p.url)}<a class="rel" href={p.url} target="_blank" rel="noopener noreferrer"><span class="k">{kind(p.url)}</span><span class="grow">{p.name}</span><span class="pr {p.status.toLowerCase()}">{p.status.toLowerCase()}</span></a>{/each}
      </div>
    {/if}
    <hr />
    {#if t.description.trim()}<div class="md">{@html md(t.description, site)}</div>{:else}<p class="muted small">No description.</p>{/if}
    <hr />
    <b class="small">Comments ({t.comments_total})</b>
    {#if older > 0}<p class="muted small">{older} older not shown {#if !all && t.comments.length > SHOWN}<button class="small ghost" onclick={() => (all = true)}>Show all {t.comments.length}</button>{/if}</p>{/if}
    {#each shown as c, i (i)}
      <div class="comment"><div class="small"><b>{c.author}</b> <span class="muted">{when(c.created)}</span></div><div class="md">{@html md(c.body, site)}</div></div>
    {:else}
      <p class="muted small">None yet.</p>
    {/each}
  {/if}
</div>

<style>
  .item { display: flex; flex-direction: column; gap: 8px; }
  .tools { display: flex; justify-content: flex-end; gap: 6px; }
  .tools.left { justify-content: flex-start; }
  .head { display: flex; flex-direction: column; gap: 4px; }
  .line { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .title { font-weight: 700; font-size: 15px; }
  .pill { border: 1px solid var(--border); border-radius: 9px; padding: 0 7px; font-size: 11.5px; color: var(--muted); }
  .pill.lab { color: var(--blue, #7fb5ff); margin-right: 4px; }
  .cat.done { color: var(--green, #6fcf8e); }
  .cat.indeterminate { color: var(--blue, #7fb5ff); }
  .cat.new { color: var(--muted); }
  .facts { display: grid; grid-template-columns: 82px 1fr; gap: 3px 6px; margin: 0; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; }
  .group { display: flex; flex-direction: column; gap: 1px; }
  .rl { margin-top: 2px; }
  .rel { display: flex; gap: 8px; align-items: center; padding: 3px 6px; border-radius: 4px; color: inherit; text-decoration: none; font-size: 12.5px; }
  .rel:hover { background: var(--panel2, #252933); }
  .rel .k { color: var(--blue, #7fb5ff); }
  .rel .cat, .rel .pr { font-size: 11.5px; }
  .pr.merged { color: #b99cff; }
  .pr.declined { color: var(--red, #f07272); }
  .pr.open { color: var(--green, #6fcf8e); }
  .grow { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  hr { border: 0; border-top: 1px solid var(--border); width: 100%; margin: 2px 0; }
  .comment { border: 1px solid var(--border); border-radius: 6px; padding: 6px 10px; background: var(--panel2, #252933); }
  .md { overflow-wrap: anywhere; font-size: 13.5px; }
  .warn { color: var(--orange, #f0a04b); }
  .err { color: var(--red, #f07272); }
</style>
