<script lang="ts">
  import { api, go, run, s, type Traits } from './store.svelte'
  import TopBar from './TopBar.svelte'
  import AccountSelect from './AccountSelect.svelte'
  import Avatar from './Avatar.svelte'
  import { onMount } from 'svelte'

  const keys: (keyof Traits)[] = ['verbosity', 'formality', 'warmth', 'directness', 'humor', 'updates']

  let brief = $state('')
  let name = $state('')
  let gender = $state<'female' | 'male' | 'nonbinary'>('female')
  let preset = $state('Balanced')
  let traits: Traits = $state({ ...(s.presets.find((p) => p.name === 'Balanced')?.traits ?? { verbosity: 5, formality: 5, warmth: 5, directness: 5, humor: 3, updates: 5 }) })
  let cwd = $state(s.settings?.folder || '~')
  let model = $state(s.settings?.model ?? '')
  let mode = $state(s.settings?.permission_mode ?? 'default')
  let why = $state('')
  let account = $state('')
  let look = $state(0)
  // A name chosen here (random until typed), so the preview is the face
  // they will really get.
  let autoName = true
  async function randomName() {
    const r = await api('POST', '/api/crew/random-name', { gender }).catch(() => null)
    if (r?.name) name = r.name
    autoName = true
  }
  onMount(randomName)
  let suggesting = $state(false)
  let busy = $state(false)

  function usePreset(n: string) {
    preset = n
    const p = s.presets.find((p) => p.name === n)
    if (p) traits = { ...p.traits }
  }

  function slide(k: keyof Traits, v: number) {
    traits[k] = v
    const p = s.presets.find((p) => p.name === preset)
    if (p && keys.some((x) => p.traits[x] !== traits[x])) preset = 'Custom'
  }

  async function suggest() {
    suggesting = true
    const r = await run(api('POST', '/api/crew/suggest', { brief }), "Couldn't suggest a personality")
    suggesting = false
    if (!r) return
    preset = r.preset
    traits = { ...r.traits }
    if (r.gender) gender = r.gender
    if (r.name && (autoName || !name.trim())) name = r.name
    why = r.why ?? ''
  }

  async function hire(e: Event) {
    e.preventDefault()
    busy = true
    const c = await run(
      api('POST', '/api/crew', { brief, name, gender, preset, traits, cwd, model: model || null, permission_mode: mode, account: account || null, look }),
      "Couldn't hire",
    )
    busy = false
    if (c) go({ k: 'crew', id: c.id, tab: 'chat' }, 'replace')
  }
</script>

<TopBar title="Hire a crew member" sub="Talk to them in their chat; work you give them becomes jobs on their board" />
<div class="page">
  <form class="page-body" onsubmit={hire}>
    <label class="field">What do you need them for? (their role)
      <textarea bind:value={brief} rows="3" placeholder="Someone careful who reviews our payment code; patient with juniors"></textarea>
    </label>
    <div>
      <button type="button" disabled={!brief.trim() || suggesting} onclick={suggest}>{suggesting ? 'Thinking…' : 'Suggest a personality'}</button>
      {#if why}<span class="muted why">{why}</span>{/if}
    </div>

    <div class="who">
      <Avatar {name} {gender} {look} size={112} />
      <div class="grow col">
        <div class="row">
          <button type="button" class="small" onclick={() => look++}>New look</button>
          <button type="button" class="small ghost" onclick={randomName}>Another name</button>
        </div>
        <p class="muted small">Their portrait comes from their name; New look draws another.</p>
      </div>
    </div>
    <div class="fields">
      <label class="field">Name <input bind:value={name} oninput={() => (autoName = false)} placeholder="a name" /></label>
      <label class="field">Gender
        <select bind:value={gender} onchange={() => autoName && randomName()}>{#each s.genders as g}<option value={g.id}>{g.label} ({g.pronouns})</option>{/each}</select>
      </label>
    </div>

    <div class="card">
      <h3>Personality</h3>
      <p class="muted small">Only how they talk to you. Every crew member works to the same standard.</p>
      <div class="presets">
        {#each s.presets as p}
          <button type="button" class="preset" class:on={preset === p.name} aria-pressed={preset === p.name} onclick={() => usePreset(p.name)}>
            <b>{p.name}</b><span>{p.blurb}</span>
          </button>
        {/each}
      </div>
      <div class="sliders">
        {#each s.traits as t, i}
          {@const k = keys[i]}
          <div class="slider">
            <div class="row"><b>{t.name}</b><span class="grow"></span><span class="muted small">{traits[k]}</span></div>
            <input type="range" min="0" max="10" value={traits[k]} aria-label={`${t.name}: from ${t.low} (0) to ${t.high} (10)`} aria-valuetext={`${traits[k]} of 10, ${traits[k] <= 3 ? t.low : traits[k] >= 7 ? t.high : 'in between'}`} oninput={(e) => slide(k, Number((e.target as HTMLInputElement).value))} />
            <div class="ends muted small"><span>{t.low}</span><span>{t.high}</span></div>
          </div>
        {/each}
      </div>
    </div>

    <div class="fields">
      <label class="field">Folder <input bind:value={cwd} required /></label>
      <label class="field">Model <input bind:value={model} placeholder="default" list="hmodels" /></label>
      <label class="field">Permissions
        <select bind:value={mode}>{#each s.modes as m}<option value={m.id}>{m.label}</option>{/each}</select>
      </label>
    </div>
    <AccountSelect bind:value={account} inherit />
    <datalist id="hmodels"><option value="opus"></option><option value="claude-opus-5-6"></option><option value="sonnet"></option><option value="haiku"></option></datalist>
    <div><button class="primary" disabled={busy || !cwd.trim()}>Hire</button></div>
  </form>
</div>

<style>
  .who {
    display: flex;
    gap: 16px;
    align-items: center;
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .why {
    margin-left: 8px;
    font-size: 13px;
  }
  .small {
    font-size: var(--fs-sm);
    margin: 2px 0 10px;
  }
  .presets {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 8px;
  }
  .preset {
    text-align: left;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .preset span {
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .preset.on {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent) inset;
  }
  .sliders {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: 12px 20px;
    margin-top: 14px;
  }
  .slider input {
    width: 100%;
    padding: 0;
    background: none;
    border: none;
    accent-color: var(--accent);
  }
  .ends {
    display: flex;
    justify-content: space-between;
    margin: 0;
  }
</style>
