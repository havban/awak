<script lang="ts">
  import { api, pluginColor, run, s, toast } from './store.svelte'
  import TopBar from './TopBar.svelte'
  import PluginField from './PluginField.svelte'

  // A plugin's page: the blocks it sends (text, items, table, form, buttons),
  // drawn as the desktop app draws them (gui/plugin_view.rs).
  let { plugin, page }: { plugin: string; page: string } = $props()
  let view = $state<any>(null)
  let error = $state<string | null>(null)
  /** Form values, by "<form>.<key>". */
  let form = $state<Record<string, string>>({})
  const source = $derived(`page:${page}`)
  const meta = $derived(s.plugins.find((p) => p.name === plugin)?.info?.contributes?.pages?.find((p: any) => p.id === page))

  async function load() {
    try {
      const v = await api<any>('POST', `/api/plugins/${encodeURIComponent(plugin)}/page/${encodeURIComponent(page)}`, {})
      // A form's starting values, unless typed already.
      for (const b of v?.blocks ?? []) {
        if (b.type !== 'form') continue
        for (const f of b.fields ?? []) {
          const k = `${b.id}.${f.key}`
          if (!(k in form)) form[k] = f.value ?? ''
        }
      }
      view = v
      error = null
    } catch (e: any) {
      error = e?.message ?? String(e)
    }
  }
  $effect(() => {
    void plugin
    void page
    view = null
    form = {}
    load()
  })

  async function act(a: any, item: string | null = null, formId: string | null = null) {
    const values: Record<string, string> = {}
    if (formId) for (const [k, v] of Object.entries(form)) if (k.startsWith(`${formId}.`)) values[k.slice(formId.length + 1)] = v
    const r = await run(api<any>('POST', `/api/plugins/${encodeURIComponent(plugin)}/action`, { source, action: a.id, item, values }))
    if (!r) return
    if (r.toast) toast({ ws: null, title: plugin, body: r.toast })
    if (r.open) window.open(r.open, '_blank', 'noopener')
    if (r.refresh) load()
  }
  const btnClass = (a: any) => `small ${a.style === 'primary' ? 'primary' : a.style === 'danger' ? 'danger' : ''}`
  const cell = (c: any) => (typeof c === 'string' ? c : JSON.stringify(c))
</script>

<TopBar title={view?.title ?? meta?.title ?? page} sub="plugin {plugin}" />
<div class="page">
  <div class="page-body wide">
    <div class="row"><span class="grow"></span><button class="small" onclick={load}>Refresh</button></div>
    {#if error}<p class="err">The plugin could not show this page: {error}</p>{/if}
    {#if !view && !error}
      <p class="muted">Loading…</p>
    {:else if view}
      {#each view.blocks ?? [] as b}
        {#if b.type === 'text'}
          <p>{b.text}</p>
        {:else if b.type === 'items'}
          {#each b.items ?? [] as it}
            <section class="card item">
              <div class="row">
                <span style="color: {pluginColor(it.status ?? '')}">●</span><b>{it.title}</b>
                {#if it.status && it.status !== 'none'}<span class="small" style="color: {pluginColor(it.status)}">{it.status}</span>{/if}
              </div>
              {#if it.subtitle}<div class="muted small">{it.subtitle}</div>{/if}
              <div class="row">
                {#if it.url}<a class="button small ghost" href={it.url} target="_blank" rel="noopener noreferrer">Open</a>{/if}
                {#each it.actions ?? [] as a}<button class={btnClass(a)} onclick={() => act(a, it.id ?? null)}>{a.label}</button>{/each}
              </div>
            </section>
          {/each}
        {:else if b.type === 'table'}
          <section class="card scroll">
            <table>
              <thead><tr>{#each b.columns ?? [] as c}<th>{c}</th>{/each}</tr></thead>
              <tbody>{#each b.rows ?? [] as r}<tr>{#each r as c}<td><code>{cell(c)}</code></td>{/each}</tr>{/each}</tbody>
            </table>
          </section>
        {:else if b.type === 'form'}
          <section class="card fields-col">
            {#each b.fields ?? [] as f}<PluginField {f} bind:value={form[`${b.id}.${f.key}`]} />{/each}
            <div><button class="small primary" onclick={() => act({ id: b.id }, null, b.id)}>{b.submit ?? 'Submit'}</button></div>
          </section>
        {:else if b.type === 'buttons'}
          <div class="row">{#each b.actions ?? [] as a}<button class={btnClass(a)} onclick={() => act(a)}>{a.label}</button>{/each}</div>
        {:else}
          <p class="muted small">(unknown block {b.type})</p>
        {/if}
      {/each}
    {/if}
  </div>
</div>

<style>
  .page-body {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .item {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .fields-col {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .scroll {
    overflow-x: auto;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    font-size: 13px;
  }
  th {
    text-align: left;
    color: var(--muted);
    font-weight: 600;
    border-bottom: 1px solid var(--border);
    padding: 4px 8px;
  }
  td {
    padding: 4px 8px;
  }
  .err {
    color: var(--red);
  }
  a.button {
    text-decoration: none;
  }
</style>
