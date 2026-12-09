<script lang="ts">
  import { api, pluginsInOrder, run, s, toast, type PluginView } from './store.svelte'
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
    toast({ ws: null, title: 'Plugins', body: `Installing from ${folder.trim()}… (a Rust project is built first)` })
    const r = await run(api<{ name: string }>('POST', '/api/plugins/install', { folder: folder.trim(), link }))
    installing = false
    if (r) {
      folder = ''
      toast({ ws: null, title: 'Plugins', body: `Installed and started ${r.name}.` })
    }
  }
  async function save(p: PluginView) {
    const values = { ...(edits[p.name] ?? {}) }
    if ((await run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/settings`, { values }))) === undefined) return
    delete edits[p.name]
    toast({ ws: null, title: p.name, body: 'Settings saved' })
  }
  async function move(p: PluginView, up: boolean) {
    const r = await run(api<any>('POST', `/api/plugins/${encodeURIComponent(p.name)}/move`, { up }))
    if (r && s.settings) s.settings.plugin_order = r.plugin_order
  }
  async function remove(p: PluginView) {
    if (!confirm(`Remove the plugin ${p.name}?`)) return
    await run(api('POST', `/api/plugins/${encodeURIComponent(p.name)}/remove`, {}))
  }
</script>

<section class="card">
  <h3>Plugins</h3>
  <p class="muted small">Programs in {s.pluginsDir || 'awak’s plugins folder'}, one folder each (see docs/plugins.md), on {s.host || 'the machine awak runs on'}.</p>
  <div class="row">
    <input class="grow" bind:value={folder} placeholder="Install from folder: a plugin, or its Rust project (built for you)" />
    <label class="check small"><input type="checkbox" bind:checked={link} />for development (link)</label>
    <button class="small primary" disabled={!folder.trim() || installing} onclick={install}>{installing ? 'Installing…' : 'Install'}</button>
    <button class="small" onclick={() => run(api('POST', '/api/plugins/reload', {}))}>Reload plugins</button>
  </div>
  <p class="muted small">Or in a terminal: <code>awak plugin install &lt;folder&gt; [--link]</code>. Linked: runs from the project; rebuild, then Restart.</p>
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
</style>
