<script lang="ts">
  // A pull request beside the chat (prs.rs, /api/pr): its state and checks,
  // its files, and their diff as on GitHub. Large files start folded.
  import { api } from './store.svelte'

  let { url }: { url: string } = $props()

  interface Pr { repo: string; number: number; title: string; url: string; branch: string; base: string; head: string; state: string; draft: boolean; additions: number; deletions: number; files: number; checks: [number, number, number] | null }
  interface FileDiff { path: string; status: string; additions: number; deletions: number; patch: string | null; previous: string | null }
  type Line = { kind: 'hunk' | 'ctx' | 'add' | 'del'; old: number | null; new: number | null; text: string }

  /** A file this long (lines changed) starts folded; lines shown before "Show all". */
  const BIG = 400
  const SHOWN = 600

  let data = $state<{ pr: Pr; files: FileDiff[] } | null>(null)
  let error = $state('')
  let toggled = $state<Record<string, boolean>>({})
  /** The file picked in the list: only its diff shows (null: all). */
  let picked = $state<string | null>(null)
  let full = $state<Record<string, boolean>>({})

  async function load() {
    error = ''
    data = null
    try {
      data = await api('POST', '/api/pr', { url })
    } catch (e: any) {
      error = e?.message ?? String(e)
    }
  }
  $effect(() => {
    void url
    load()
  })

  /** A file's patch as lines with their old and new line numbers. */
  function lines(patch: string): Line[] {
    let o = 0, n = 0
    const out: Line[] = []
    for (const l of patch.split('\n')) {
      if (l.startsWith('@@')) {
        const m = l.match(/-(\d+)(?:,\d+)? \+(\d+)/)
        o = m ? +m[1] : 1
        n = m ? +m[2] : 1
        out.push({ kind: 'hunk', old: null, new: null, text: l })
      } else if (l.startsWith('+')) out.push({ kind: 'add', old: null, new: n++, text: l })
      else if (l.startsWith('-')) out.push({ kind: 'del', old: o++, new: null, text: l })
      else if (l.startsWith('\\')) out.push({ kind: 'hunk', old: null, new: null, text: l })
      else out.push({ kind: 'ctx', old: o++, new: n++, text: ' ' + l.slice(1) })
    }
    return out
  }
  const mark = (st: string) => (st === 'added' ? ['A', 'a'] : st === 'removed' ? ['D', 'd'] : st === 'renamed' ? ['R', 'r'] : ['M', 'm'])
  const shownState = (p: Pr) => (p.state === 'merged' ? ['Merged', 'merged'] : p.state === 'closed' ? ['Closed', 'closed'] : p.draft ? ['Draft', 'draft'] : ['Open', 'open'])
</script>

<div class="pr">
  <div class="tools">
    <button class="small ghost" onclick={load}>↻ Refresh</button>
    <a class="btnlink small" href={url} target="_blank" rel="noopener noreferrer" data-browser>Open in browser ↗</a>
  </div>
  {#if error}
    <p class="err small">Could not read it from GitHub: {error}</p>
  {:else if !data}
    <p class="muted small">Reading the pull request from GitHub…</p>
  {:else}
    {@const p = data.pr}
    <div class="head">
      <div class="line"><b>{p.repo}</b><span class="muted">#{p.number}</span><span class="st {shownState(p)[1]}">{shownState(p)[0]}</span><span class="grow"></span><span class="plus">+{p.additions}</span><span class="minus">−{p.deletions}</span></div>
      <div>{p.title}</div>
      <div class="facts small">
        <code>{p.branch}</code><span class="muted">→ {p.base}</span>
        {#if p.checks}
          <span class="muted">· checks</span>
          {#if p.checks[0]}<span class="plus">● {p.checks[0]} passed</span>{/if}
          {#if p.checks[1]}<span class="minus">● {p.checks[1]} failed</span>{/if}
          {#if p.checks[2]}<span class="run">● {p.checks[2]} running</span>{/if}
          {#if !p.checks[0] && !p.checks[1] && !p.checks[2]}<span class="muted">none</span>{/if}
        {/if}
        <span class="muted">· {p.files} file{p.files === 1 ? '' : 's'}</span>
      </div>
    </div>
    <!-- The files stay in view while the diffs scroll; each opens its own. -->
    <div class="names">
      <button class="line small pick" class:on={picked === null} onclick={() => (picked = null)}><span class="grow">All files ({data.files.length})</span><span class="plus">+{p.additions}</span><span class="minus">−{p.deletions}</span></button>
      {#each data.files as f (f.path)}<button class="line small pick" class:on={picked === f.path} onclick={() => { picked = f.path; document.querySelector('.outputs')?.scrollTo({ top: 0 }) }}><span class="mk {mark(f.status)[1]}">{mark(f.status)[0]}</span><span class="grow">{f.path}</span><span class="plus">+{f.additions}</span><span class="minus">−{f.deletions}</span></button>{/each}
    </div>
    {#each data.files.filter((f) => picked === null || f.path === picked) as f (f.path)}
      {@const big = f.additions + f.deletions > BIG && picked === null}
      {@const open = big === !!toggled[f.path]}
      <div class="file">
        <button class="fh" onclick={() => (toggled[f.path] = !toggled[f.path])}>
          <span class="muted">{open ? '▾' : '▸'}</span><span class="mk {mark(f.status)[1]}">{mark(f.status)[0]}</span>
          <code class="grow">{f.previous && f.status === 'renamed' ? `${f.previous} → ${f.path}` : f.path}</code><span class="plus">+{f.additions}</span><span class="minus">−{f.deletions}</span>
        </button>
        {#if open}
          {#if f.patch === null}
            <p class="muted small pad">No preview: a binary file, or too large to show.</p>
          {:else}
            {@const ls = lines(f.patch)}
            <div class="diff">
              {#each full[f.path] ? ls : ls.slice(0, SHOWN) as l, i (i)}<div class="dl {l.kind}"><span class="n">{l.old ?? ''}</span><span class="n">{l.new ?? ''}</span><span class="t">{l.text}</span></div>{/each}
            </div>
            {#if !full[f.path] && ls.length > SHOWN}<button class="small ghost pad" onclick={() => (full[f.path] = true)}>Show all {ls.length} lines</button>{/if}
          {/if}
        {:else if big}
          <p class="muted small pad">Large diff ({f.additions + f.deletions} lines changed): click the file to show it.</p>
        {/if}
      </div>
    {/each}
  {/if}
</div>

<style>
  .pr { display: flex; flex-direction: column; gap: 8px; }
  .tools { display: flex; justify-content: flex-end; gap: 6px; }
  .head { display: flex; flex-direction: column; gap: 3px; }
  .line { display: flex; gap: 6px; align-items: center; }
  .grow { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .facts { display: flex; flex-wrap: wrap; gap: 5px; align-items: center; }
  .facts code { color: var(--blue, #7fb5ff); }
  .plus { color: var(--green, #6fcf8e); }
  .minus { color: var(--red, #f07272); }
  .run { color: var(--orange, #f0a04b); }
  .st.open { color: var(--green, #6fcf8e); }
  .st.closed { color: var(--red, #f07272); }
  .st.merged { color: #b99cff; }
  .st.draft { color: var(--muted); }
  .mk { font-weight: 700; width: 12px; }
  .mk.a { color: var(--green, #6fcf8e); }
  .mk.d { color: var(--red, #f07272); }
  .mk.r { color: var(--blue, #7fb5ff); }
  .mk.m { color: var(--orange, #f0a04b); }
  .names { display: flex; flex-direction: column; gap: 1px; position: sticky; top: -10px; z-index: 2; background: var(--panel); max-height: 230px; overflow-y: auto; padding: 4px 0 6px; border-bottom: 1px solid var(--border); }
  .pick { width: 100%; background: none; border: 1px solid transparent; border-radius: 5px; padding: 2px 6px; color: inherit; text-align: left; cursor: pointer; font: inherit; }
  .pick:hover { background: var(--panel2, #252933); }
  .pick.on { background: var(--panel2, #252933); border-color: var(--border); }
  .file { border: 1px solid var(--border); border-radius: 6px; overflow: hidden; }
  .fh { display: flex; gap: 8px; align-items: center; width: 100%; background: none; border: 0; padding: 5px 8px; color: inherit; text-align: left; cursor: pointer; font-size: 12.5px; }
  .diff { overflow-x: auto; font-family: ui-monospace, monospace; font-size: 11.5px; line-height: 1.5; }
  .dl { display: flex; white-space: pre; min-width: max-content; }
  .dl .n { width: 34px; flex: none; text-align: right; color: var(--muted); padding-right: 8px; }
  .dl.add { background: #1d3527; color: #d3f5dc; }
  .dl.del { background: #3b2124; color: #f7d4d6; }
  .dl.hunk { background: #1c2535; color: var(--blue, #7fb5ff); }
  .pad { padding: 4px 10px; }
  .err { color: var(--red, #f07272); }
</style>
