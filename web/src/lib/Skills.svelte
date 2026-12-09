<script lang="ts">
  import { onMount } from 'svelte'
  import { api, go, run, s, shortPath, toast, wsById, type SkillDraft } from './store.svelte'
  import TopBar from './TopBar.svelte'

  // Claude Code skills (skills.rs): drafts a chat handed over, waiting to be
  // saved, then every skill, for all projects and per project.
  type Skill = { name: string; description: string; path: string; kind: 'everywhere' | 'project'; label: string }

  let skills = $state<Skill[] | null>(null)
  let open = $state<Record<string, string | null>>({})
  let deleting = $state<string | null>(null)
  const drafts = $derived(s.skillDrafts.slice().reverse())
  const manyAccounts = $derived((s.accounts?.length ?? 1) > 1)
  // Grouped by where they are, in the server's order.
  const groups = $derived.by(() => {
    const out: { head: string; list: Skill[] }[] = []
    for (const k of skills ?? []) {
      const head = k.kind === 'everywhere' ? (manyAccounts ? `All projects · ${k.label}` : 'All projects') : shortPath(k.label)
      if (out.at(-1)?.head !== head) out.push({ head, list: [] })
      out.at(-1)!.list.push(k)
    }
    return out
  })

  async function refresh() {
    const r = await run(api<{ skills: Skill[]; drafts: SkillDraft[] }>('POST', '/api/skills'))
    if (r) {
      skills = r.skills
      s.skillDrafts = r.drafts
    }
  }
  onMount(refresh)

  const project = (d: SkillDraft) => d.cwd.split('/').filter(Boolean).at(-1) ?? d.cwd
  const replaces = (d: SkillDraft) => (skills ?? []).some((k) => k.name === d.name && (k.kind === 'everywhere' || k.label === d.cwd))

  async function save(d: SkillDraft, everywhere: boolean) {
    const r = await run(api<{ file: string }>('POST', `/api/skills/drafts/${d.id}/save`, { everywhere }))
    if (r) {
      toast({ ws: null, title: `Saved ${d.name}`, body: shortPath(r.file) })
      refresh()
    }
  }
  const discard = (d: SkillDraft) => run(api('POST', `/api/skills/drafts/${d.id}/discard`, {}))

  async function toggle(k: Skill) {
    if (k.path in open) {
      delete open[k.path]
      return
    }
    open[k.path] = null
    const r = await run(api<{ text: string }>('POST', '/api/skills/read', { path: k.path }))
    open[k.path] = r?.text ?? ''
  }
  async function remove(k: Skill) {
    deleting = null
    await run(api('POST', '/api/skills/delete', { path: k.path }))
    refresh()
  }
  /** `/name ` in the open chat's message box, or the chat that drafted it. */
  function use(k: Skill) {
    const id = s.view.k === 'ws' ? s.view.id : (s.lastWs ?? null)
    if (!id || !wsById(id)) {
      toast({ ws: null, title: 'Open a chat first', body: `Then type /${k.name} there.` })
      return
    }
    // The chat keeps its unsent text in this browser (Chat.svelte), and reads it on opening.
    try {
      const d = JSON.parse(localStorage.getItem('awak-drafts') || '{}')
      d[id] = `/${k.name} `
      localStorage.setItem('awak-drafts', JSON.stringify(d))
    } catch {}
    go({ k: 'ws', id })
  }
  let shownDraft = $state<Record<string, boolean>>({})
</script>

<TopBar title="Skills" sub="Procedures Claude picks up when a task matches, or that you start with /name" />
<div class="page">
  <div class="page-body">
    <p class="muted small">Make one from a chat: open its 💬 Your prompts panel, then Make a skill from this chat. The chat drafts it; nothing is saved until you say where.</p>

    {#if drafts.length}
      <h3>Drafts to save</h3>
      {#each drafts as d (d.id)}
        <section class="card draft">
          <div class="row"><code class="name grow">{d.name}</code><span class="muted small">from {d.chat} · {new Date(d.at).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })}</span></div>
          <p>{d.description}</p>
          {#if replaces(d)}<p class="small warn-text">A skill with this name exists: saving replaces it.</p>{/if}
          {#if shownDraft[d.id]}<pre>{d.text}</pre>{/if}
          <div class="row">
            <button class="small primary" onclick={() => save(d, true)}>Save for all projects</button>
            <button class="small" onclick={() => save(d, false)}>Save for {project(d)}</button>
            <button class="small ghost" onclick={() => (shownDraft[d.id] = !shownDraft[d.id])}>{shownDraft[d.id] ? 'Hide text' : 'Read it'}</button>
            <span class="grow"></span>
            <button class="small ghost" onclick={() => discard(d)}>Discard</button>
          </div>
        </section>
      {/each}
    {/if}

    {#if skills === null}
      <p class="muted">Looking…</p>
    {:else if !skills.length && !drafts.length}
      <p class="muted">No skills yet.</p>
    {/if}
    {#each groups as g (g.head)}
      <section class="card">
        <h3>{g.head}</h3>
        {#each g.list as k (k.path)}
          <div class="skill">
            <button class="ghost text grow" onclick={() => toggle(k)}><code class="name">{k.name}</code><span class="muted small desc">{k.description}</span></button>
            <button class="small ghost" onclick={() => use(k)}>Use</button>
            {#if deleting === k.path}
              <button class="small danger" onclick={() => remove(k)}>Delete it</button>
            {:else}
              <button class="small ghost" onclick={() => (deleting = k.path)}>Delete</button>
            {/if}
          </div>
          {#if k.path in open}
            {#if open[k.path] === null}<p class="muted small">Reading…</p>{:else}<pre>{open[k.path]}</pre><p class="muted small"><code>{shortPath(k.path)}</code></p>{/if}
          {/if}
        {/each}
      </section>
    {/each}
  </div>
</div>

<style>
  .page-body {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .draft {
    border-color: var(--orange);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .draft p {
    margin: 0;
  }
  .name {
    color: var(--blue);
    font-size: 14px;
  }
  .warn-text {
    color: var(--orange);
  }
  .skill {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-top: 6px;
  }
  .text {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    text-align: left;
    min-width: 0;
    gap: 2px;
  }
  .desc {
    white-space: normal;
  }
  pre {
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 10px;
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
    margin: 6px 0 0;
    max-height: 420px;
    overflow: auto;
  }
</style>
