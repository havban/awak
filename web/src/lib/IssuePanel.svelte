<script lang="ts">
  // A GitHub issue beside the chat (items.rs, /api/issue): its state,
  // labels, people, the pull requests that mention it, its body and its
  // comments, newest last.
  import { api } from './store.svelte'
  import { md } from './format'
  import { when } from './items'

  let { url, site = null }: { url: string; site?: string | null } = $props()

  type Comment = { author: string; created: string; body: string }
  interface Issue { repo: string; number: number; title: string; url: string; state: string; reason: string; labels: { name: string; color: string }[]; assignees: string[]; author: string; created: string; updated: string; body: string; comments: Comment[]; comments_total: number; prs: string[] }

  /** Comments shown before "Show all". */
  const SHOWN = 10

  let i = $state<Issue | null>(null)
  let error = $state('')
  let all = $state(false)

  async function load() {
    i = null
    error = ''
    all = false
    try {
      i = (await api<{ issue: Issue }>('POST', '/api/issue', { url })).issue
    } catch (e: any) {
      error = e?.message ?? String(e)
    }
  }
  $effect(() => {
    void url
    load()
  })
  const shownState = $derived(!i ? ['', ''] : i.state === 'open' ? ['Open', 'open'] : i.reason === 'not_planned' ? ['Closed · not planned', 'np'] : i.reason === 'duplicate' ? ['Closed · duplicate', 'np'] : ['Closed', 'closed'])
  const shown = $derived(i ? (all ? i.comments : i.comments.slice(-SHOWN)) : [])
  const older = $derived(i ? i.comments_total - shown.length : 0)
  const short = (pr: string) => pr.replace(/^https:\/\/github\.com\/[\w.-]+\/([\w.-]+)\/pull\/(\d+).*/, '$1#$2')
</script>

<div class="item">
  <div class="tools">
    <button class="small ghost" onclick={load}>↻ Refresh</button>
    <a class="btnlink small" href={url} target="_blank" rel="noopener noreferrer" data-browser>Open in browser ↗</a>
  </div>
  {#if error}
    <p class="err small">Could not read it from GitHub: {error}</p>
  {:else if !i}
    <p class="muted small">Reading the issue from GitHub…</p>
  {:else}
    <div class="head">
      <div class="line"><b>{i.repo}</b><span class="muted">#{i.number}</span><span class="pill {shownState[1]}">{shownState[0]}</span></div>
      <div class="title">{i.title}</div>
    </div>
    <dl class="facts small">
      <dt>Opened by</dt><dd>{i.author} · {when(i.created)}</dd>
      <dt>Assignees</dt><dd>{i.assignees.length ? i.assignees.join(', ') : 'None'}</dd>
      {#if i.labels.length}<dt>Labels</dt><dd>{#each i.labels as l (l.name)}<span class="pill lab" style="color:#{l.color};border-color:#{l.color}">{l.name}</span>{/each}</dd>{/if}
      <dt>Updated</dt><dd class="muted">{when(i.updated)}</dd>
    </dl>
    {#if i.prs.length}
      <div class="group"><span class="muted small">Linked pull requests</span>{#each i.prs as p (p)}<a class="rel" href={p} target="_blank" rel="noopener noreferrer">{short(p)}</a>{/each}</div>
    {/if}
    <hr />
    {#if i.body.trim()}<div class="md">{@html md(i.body, site)}</div>{:else}<p class="muted small">No description.</p>{/if}
    <hr />
    <b class="small">Comments ({i.comments_total})</b>
    {#if older > 0}<p class="muted small">{older} older not shown {#if !all && i.comments.length > SHOWN}<button class="small ghost" onclick={() => (all = true)}>Show all {i.comments.length}</button>{/if}</p>{/if}
    {#each shown as c, n (n)}
      <div class="comment"><div class="small"><b>{c.author}</b> <span class="muted">{when(c.created)}</span></div><div class="md">{@html md(c.body, site)}</div></div>
    {:else}
      <p class="muted small">None yet.</p>
    {/each}
  {/if}
</div>

<style>
  .item { display: flex; flex-direction: column; gap: 8px; }
  .tools { display: flex; justify-content: flex-end; gap: 6px; }
  .head { display: flex; flex-direction: column; gap: 4px; }
  .line { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .title { font-weight: 700; font-size: 15px; }
  .pill { border: 1px solid var(--border); border-radius: 9px; padding: 0 7px; font-size: 11.5px; color: var(--muted); }
  .pill.lab { margin-right: 4px; }
  .pill.open { color: var(--green, #6fcf8e); border-color: currentColor; }
  .pill.closed { color: #b99cff; border-color: currentColor; }
  .facts { display: grid; grid-template-columns: 82px 1fr; gap: 3px 6px; margin: 0; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; }
  .group { display: flex; flex-direction: column; gap: 1px; }
  .rel { padding: 3px 6px; color: var(--blue, #7fb5ff); text-decoration: none; font-size: 12.5px; }
  hr { border: 0; border-top: 1px solid var(--border); width: 100%; margin: 2px 0; }
  .comment { border: 1px solid var(--border); border-radius: 6px; padding: 6px 10px; background: var(--panel2, #252933); }
  .md { overflow-wrap: anywhere; font-size: 13.5px; }
  .err { color: var(--red, #f07272); }
</style>
