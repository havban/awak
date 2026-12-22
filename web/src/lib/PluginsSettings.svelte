<script lang="ts">
  import { api, pluginsInOrder, run, s, toast, type GitListing, type GitSource, type PluginView, confirmAsk } from './store.svelte'
  import PluginField from './PluginField.svelte'

  // Settings → Plugins: install, reload, and each plugin's state, order,
  // restart, remove and its own settings (saved on their own).
  let folder = $state('')
  let link = $state(false)
  let installing = $state(false)
  /** Edited values, by plugin then key (a secret left empty keeps its value). */
  let edits = $state<Record<string, Record<string, string>>>({})
  const list = $derived(pluginsInOrder())

  function value(p: PluginView, key: string, secret: boolean): string {
    return edits[p.name]?.[key] ?? (secret ? '' : (p.settings[key] ?? ''))
  }
  function field(p: PluginView, f: any) {
    const secret = f.type === 'secret'
    return secret && p.secret_set.includes(f.key) ? { ...f, help: `${f.help ?? ''} (set; leave empty to keep it)`.trim() } : f
  }
  async function install() {
    if (!folder.trim()) return
    installing = true
    toast({ ws: null, title: 'Installing a plugin', body: `From ${folder.trim()}… (a Rust project is built first)` })
    const r = await run(api<{ name: string }>('POST', '/api/plugins/install', { folder: folder.trim(), link }), "Couldn't install the plugin")
    installing = false
    if (r) {
      folder = ''
      toast({ ws: null, title: 'Plugin installed', body: `Installed and started ${r.name}.` })
    }
  }
  // Add from git: the repo, its ref, the plugin folders found there and the ones picked.
  let gitUrl = $state('')
  let gitRef = $state('')
  let gitAuto = $state(true)
  let found = $state<GitListing | null>(null)
  let findError = $state('')
  let picked = $state<string[]>([])
  let gitBusy = $state<'' | 'find' | 'install'>('')
  /** A new ref typed for a git plugin, by plugin. */
  let refs = $state<Record<string, string>>({})

  function resetFound() {
    found = null
    findError = ''
    picked = []
  }
  async function find() {
    if (!gitUrl.trim()) return
    gitBusy = 'find'
    resetFound()
    try {
      found = await api<GitListing>('POST', '/api/plugin-git/find', { url: gitUrl.trim(), ref: gitRef.trim() })
      if (found.plugins.length === 1) picked = [found.plugins[0].path]
    } catch (e: any) {
      findError = e?.message ?? String(e)
    }
    gitBusy = ''
  }
  function pick(path: string, on: boolean) {
    picked = on ? [...picked.filter((p) => p !== path), path] : picked.filter((p) => p !== path)
  }
  async function installGit() {
    if (!found || !picked.length) return
    gitBusy = 'install'
    toast({ ws: null, title: 'Installing plugins', body: `From ${found.url}… (a Rust plugin is built first)` })
    const r = await run(api<{ names: string[] }>('POST', '/api/plugin-git/install', { url: found.url, ref: found.ref, paths: picked, auto_update: gitAuto }))
    gitBusy = ''
    if (r) {
      gitUrl = ''
      gitRef = ''
      gitAuto = true
      resetFound()
      toast({ ws: null, title: 'Plugins installed', body: `Installed and started ${r.names.join(', ')}.` })
    }
  }
  /** What an update or a ref change did, as a toast (nothing when nothing changed). */
  function told(o: any) {
    if (!o) return
    if (o.error) toast({ ws: null, title: o.name, body: `Not updated: ${o.error}` })
    else if (o.changed) toast({ ws: null, title: o.name, body: `Installed ${o.to.slice(0, 7)} and restarted` })
  }
  async function reload(p: PluginView) {
    told(await run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/update`, { force: true })))
  }
  async function setSource(p: PluginView, body: { ref?: string; auto_update?: boolean }) {
    const o = await run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/source`, body))
    if (body.ref !== undefined && o) delete refs[p.name]
    told(o)
  }
  function when(t: string): string {
    const d = new Date(t)
    return isNaN(d.getTime()) ? '' : d.toLocaleString(undefined, { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' })
  }
  function refLabel(src: GitSource): string {
    return src.ref || 'default branch'
  }
  async function save(p: PluginView) {
    const values = { ...(edits[p.name] ?? {}) }
    if ((await run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/settings`, { values }), `Couldn't save ${p.name}'s settings`)) === undefined) return
    delete edits[p.name]
    toast({ ws: null, title: `${p.name}: settings saved`, body: '' })
  }
  async function move(p: PluginView, up: boolean) {
    const r = await run(api<any>('POST', `/api/plugins/${encodeURIComponent(p.name)}/move`, { up }), "Couldn't move the plugin")
    if (r && s.settings) s.settings.plugin_order = r.plugin_order
  }
  async function remove(p: PluginView) {
    if (!(await confirmAsk({ title: `Remove plugin “${p.name}”?`, body: 'Its pages and settings go away.', confirm: 'Remove', cancel: 'Keep', danger: true }))) return
    await run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/remove`, {}), "Couldn't remove the plugin")
  }
</script>

<section class="card">
  <h3>Plugins</h3>
  <p class="muted small">Programs in {s.pluginsDir || 'awak’s plugins folder'}, one folder each (how to make one: <a href="https://awak.sh/docs/plugins/" target="_blank" rel="noopener noreferrer">the plugins guide on awak.sh</a>), on {s.host || 'the machine awak runs on'}.</p>
  <div class="row">
    <input class="grow" bind:value={folder} placeholder="Install from folder: a plugin, or its Rust project (built for you)" aria-label="Install from folder" />
    <label class="check small"><input type="checkbox" bind:checked={link} />for development (link)</label>
    <button class="small primary" disabled={!folder.trim() || installing} onclick={install}>{installing ? 'Installing…' : 'Install'}</button>
    <button class="small" onclick={() => run(api('POST', '/api/plugins/reload', {}), "Couldn't reload the plugins")}>Reload plugins</button>
  </div>
  <p class="muted small">Or in a terminal: <code>awak plugin install &lt;folder&gt; [--link]</code>. Linked: runs from the project; rebuild, then Restart.</p>
</section>
<section class="card git">
  <h4>Add from git</h4>
  <div class="row">
    <input class="grow" bind:value={gitUrl} oninput={resetFound} onkeydown={(e) => e.key === 'Enter' && find()} placeholder="Repository: https://…, git@host:owner/repo, or a folder" aria-label="Git repository" />
    <input class="ref" bind:value={gitRef} oninput={resetFound} onkeydown={(e) => e.key === 'Enter' && find()} placeholder="branch, tag or commit; empty: default branch" aria-label="Branch, tag or commit" />
    <button class="small" disabled={!gitUrl.trim() || !!gitBusy} onclick={find}>{gitBusy === 'find' ? 'Finding…' : 'Find plugins'}</button>
  </div>
  {#if findError}<p class="small err">{findError}</p>{/if}
  {#if found}
    <p class="muted small">{found.plugins.length} plugin{found.plugins.length === 1 ? '' : 's'} at {found.ref ? `${found.kind} ${found.ref}` : 'the default branch'} ({found.commit.slice(0, 7)})</p>
    {#if !found.plugins.length}<p class="muted small">No folder with a plugin.json in this repo.</p>{/if}
    {#each found.plugins as f (f.path)}
      <label class="check found">
        <input type="checkbox" checked={picked.includes(f.path)} onchange={(e) => pick(f.path, e.currentTarget.checked)} />
        <b>{f.name || f.path || 'root'}</b>
        <code class="muted small">{f.path || '(the repo’s root)'}</code>
        {#if f.description}<span class="muted small">{f.description}</span>{/if}
      </label>
    {/each}
    <div class="row">
      <label class="check small"><input type="checkbox" bind:checked={gitAuto} />Update automatically (a branch is checked every few hours)</label>
      <span class="grow"></span>
      <button class="small primary" disabled={!picked.length || !!gitBusy} onclick={installGit}>{gitBusy === 'install' ? 'Installing…' : 'Install'}</button>
    </div>
  {/if}
  <p class="muted small">Installing runs the repo’s build for a Rust plugin (its build script too): add only repos you trust. git uses the access of {s.host || 'the machine awak runs on'} (ssh keys, credential helper). Or: <code>awak plugin install --git &lt;url&gt; --path &lt;folder&gt;</code>.</p>
</section>
{#if !list.length}<p class="muted">No plugins yet.</p>{/if}
{#each list as p, i (p.name)}
  {@const fields = p.info?.contributes?.settings ?? []}
  <section class="card plugin">
    <div class="row">
      <b>{p.name}</b><span class="muted small">{p.info?.version ?? ''}</span>
      <span class="small" style="color: var({p.status === 'running' ? '--green' : p.status === 'error' ? '--red' : '--muted'})">{p.status}</span>
      <span class="grow"></span>
      <button class="small ghost" disabled={i === 0} onclick={() => move(p, true)} aria-label="Up">▲</button>
      <button class="small ghost" disabled={i === list.length - 1} onclick={() => move(p, false)} aria-label="Down">▼</button>
      <button class="small" onclick={() => run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/restart`, {}))}>Restart</button>
      <button class="small ghost danger" onclick={() => remove(p)}>Remove</button>
    </div>
    {#if p.info?.description}<p class="muted small">{p.info.description}</p>{/if}
    {#if p.error}<p class="small" style="color: var({p.status === 'error' ? '--red' : '--muted'})">{p.error}</p>{/if}
    {#if p.source}
      {@const src = p.source}
      <div class="src">
        <p class="small"><span class="muted">git</span> <code>{src.url}{src.path ? ` · ${src.path}` : ''} · {refLabel(src)} · {src.commit.slice(0, 7)}</code></p>
        <div class="row">
          {#if src.kind === 'tag' || src.kind === 'commit'}
            <span class="muted small">Pinned to a {src.kind} (no updates)</span>
          {:else}
            <label class="check small"><input type="checkbox" checked={src.auto_update} disabled={p.updating} onchange={(e) => setSource(p, { auto_update: e.currentTarget.checked })} />Update automatically</label>
          {/if}
          <span class="grow"></span>
          <input class="ref small" value={refs[p.name] ?? src.ref} oninput={(e) => (refs[p.name] = e.currentTarget.value)} onkeydown={(e) => e.key === 'Enter' && refs[p.name] !== undefined && setSource(p, { ref: refs[p.name] })} placeholder="branch, tag or commit" aria-label="Ref of {p.name}" />
          <button class="small ghost" disabled={p.updating || refs[p.name] === undefined || refs[p.name].trim() === src.ref} onclick={() => setSource(p, { ref: refs[p.name] })}>Switch</button>
          <button class="small reload" disabled={p.updating} onclick={() => reload(p)}>{p.updating ? 'Updating…' : 'Reload from repo'}</button>
        </div>
        {#if src.checked}<p class="muted small">Checked {when(src.checked)}</p>{/if}
        {#if src.error}<p class="small err">Last update failed (this version keeps running): {src.error}</p>{/if}
      </div>
    {/if}
    {#each fields as f (f.key)}
      <PluginField f={field(p, f)} bind:value={() => value(p, f.key, f.type === 'secret'), (v) => ((edits[p.name] ??= {})[f.key] = v)} />
    {/each}
    {#if fields.length}<div><button class="small primary" onclick={() => save(p)}>Save</button></div>{/if}
  </section>
{/each}

<style>
  .plugin {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .plugin p {
    margin: 0;
  }
  .git {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: 12px;
  }
  .git h4,
  .git p {
    margin: 0;
  }
  input.ref {
    width: 260px;
    max-width: 100%;
  }
  input.ref.small {
    width: 180px;
  }
  .found {
    display: flex;
    align-items: baseline;
    gap: 8px;
    flex-wrap: wrap;
    padding-left: 4px;
  }
  .src {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .src code {
    overflow-wrap: anywhere;
  }
  .err {
    color: var(--red);
  }
  .check {
    display: inline-flex;
    gap: 6px;
    align-items: center;
  }
  .check input {
    min-height: 0;
  }
</style>
