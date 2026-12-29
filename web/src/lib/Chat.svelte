<script module lang="ts">
  /** Each chat's side panel as it was left (this page's life). */
  const panels: Record<string, { outputs: boolean; prompts: boolean; routine: boolean; tabs: string[]; tab: string | null }> = {}
</script>

<script lang="ts">
  import { tick, untrack } from 'svelte'
  import { accountName, agentName, api, cronWords, go, isConcierge, kTokens, outlookLines, run, s, shortPath, splitRoutine, toast, tokensLine, usd, wsTitle, type Ws } from './store.svelte'
  import { md, messageParts, toolSummary } from './format'
  import Header from './Header.svelte'
  import Perm from './Perm.svelte'
  import Attachment from './Attachment.svelte'
  import PrPanel from './PrPanel.svelte'
  import IssuePanel from './IssuePanel.svelte'
  import TicketPanel from './TicketPanel.svelte'
  import JenkinsPanel from './JenkinsPanel.svelte'
  import { itemOf as linkItem, jenkinsRoots } from './items'
  import { KINDS, outputsOf } from './outputs'
  import { attachable, pickFiles } from './attach'

  let { ws, header = true, readonly = false }: { ws: Ws; header?: boolean; readonly?: boolean } = $props()

  // Each chat keeps its unsent text (in this browser): switching chats puts
  // the text away and brings back the other chat's.
  const DRAFTS = 'awak-drafts'
  function drafts(): Record<string, string> {
    try {
      return JSON.parse(localStorage.getItem(DRAFTS) || '{}')
    } catch {
      return {}
    }
  }
  function keepDraft(id: string, t: string) {
    try {
      const d = drafts()
      if (t.trim()) d[id] = t
      else delete d[id]
      localStorage.setItem(DRAFTS, JSON.stringify(d))
    } catch {}
  }
  let text = $state(untrack(() => drafts()[ws.id] ?? ''))
  let draftFor = untrack(() => ws.id)
  $effect.pre(() => {
    const id = ws.id
    if (id === draftFor) return
    untrack(() => {
      keepDraft(draftFor, text)
      draftFor = id
      text = drafts()[id] ?? ''
      sugg = []
    })
  })
  $effect(() => keepDraft(draftFor, text))
  let sending = $state(false)
  let scroller: HTMLElement | undefined = $state()
  let stick = $state(true)

  type Item =
    | { k: 'user'; text: string; from?: string | null; queue: 'queued' | 'taken' | 'lost'; uuid?: string; withClaude?: boolean; ts?: string; account?: string }
    | { k: 'text'; text: string }
    | { k: 'thinking'; text: string }
    | { k: 'tool'; block: any; result?: any }
    | { k: 'perm'; req: any; decision?: string }
    | { k: 'result'; ev: any }
    | { k: 'sys'; text: string; err?: boolean }
    | { k: 'concierge'; text: string }
    | Agent

  /** A sub-agent (the Agent tool): its own steps, nested sub-agents too. */
  type Agent = {
    k: 'agent'
    block: any
    result?: any
    taskId?: string
    desc: string
    kind: string
    /** A shell command in the background, not an agent: no steps, nobody to message. */
    command?: boolean
    status: 'running' | 'completed' | 'failed' | 'stopped'
    progress?: string
    tokens?: number
    uses?: number
    children: Item[]
    /** Progress lines in order: an agent a sub-agent started has no messages of its own. */
    history: string[]
    /** A forked command (a skill like /code-review): Claude sends its steps when it is done. */
    fork?: boolean
  }

  /** What a background task is called ("local_bash" is Claude's own word). */
  const taskKind = (t?: string) => (t === 'local_bash' ? 'Command' : t === 'local_agent' ? 'Agent' : t || 'Task')
  /** The list opened or folded by hand; else it folds when over two run, so it never takes the chat's room. */
  let runPick = $state<boolean | null>(null)
  /** "Running now": the running sub-agents, each after its parent and one
   *  level deeper. Shown above the message box so they stay in view when
   *  the chat scrolls on. */
  const running = $derived.by(() => {
    const out: { a: Agent; depth: number }[] = []
    const walk = (list: Item[], depth: number) => {
      for (const it of list) {
        if (it.k !== 'agent') continue
        const on = it.status === 'running'
        if (on) out.push({ a: it, depth })
        walk(it.children, depth + (on ? 1 : 0))
      }
    }
    walk(items, 0)
    return out
  })
  const runOpen = $derived(runPick ?? running.length <= 2)

  /** A message's attached files (lines that are a path in the uploads
   *  folder) and the rest of its text. */
  /** An uploaded file's saved name: 8 hex digits, a dash, a clean name. */
  const SAVED = /[\/\\]uploads[\/\\][0-9a-f]{8}-[A-Za-z0-9._-]+/g
  /** A message's attached files and the rest of its text. A path may sit
   *  inside a line ("how do I start the run? /Users/…/uploads/3ce567f9-x.png"),
   *  its folder with spaces ("Application Support"): it starts at the last
   *  "/" before the name that begins the line or follows a space. */
  function attachments(text: string): { rest: string; files: string[] } {
    const files: string[] = []
    const rest: string[] = []
    for (let line of text.split('\n')) {
      let m: RegExpExecArray | null
      const found: [number, number][] = []
      SAVED.lastIndex = 0
      while ((m = SAVED.exec(line))) {
        let start = -1
        for (let j = m.index; j >= 0; j--) if (line[j] === '/' && (j === 0 || /\s/.test(line[j - 1]))) { start = j; break }
        if (start >= 0) found.push([start, m.index + m[0].length])
      }
      files.push(...found.map(([a, b]) => line.slice(a, b)))
      for (const [a, b] of found.reverse()) line = line.slice(0, a) + line.slice(b)
      if (line.trim() || !found.length) rest.push(line.trimEnd())
    }
    return { rest: rest.join('\n').trim(), files }
  }
  /** The files in the message being written, shown above the box. */
  const composing = $derived(attachments(text).files)
  function unattach(path: string) {
    // Its line goes if nothing else was on it.
    text = text.split('\n').flatMap((l) => (l.includes(path) ? [l.replace(path, '').trimEnd()].filter((x) => x.trim()) : [l])).join('\n')
    box?.focus()
  }

  /** The commands and skills known for this chat's folder: they stand out anywhere in a message. */
  let known = $state<string[]>([])
  $effect(() => {
    const id = ws.id
    api<{ items: string[] }>('POST', `/api/workspaces/${id}/commands`).then((r) => { if (id === ws.id) known = r.items }).catch(() => {})
  })

  /** The Outputs panel: what the chat made (open or not, kept in this browser). */
  const outputs = $derived(outputsOf(s.events[ws.id] ?? [], s.jira?.url || s.settings?.jira_site || null))
  /** The Jira sites links may be on (the chat's, JIRA_URL, Settings'), and
   * the one bare ticket keys link to. */
  /** Where tickets and Jenkins runs are known to be. */
  const itemSites = $derived([...outputs.jira, ...jenkinsRoots([s.settings?.jenkins_review_job, s.jenkins?.job, s.jenkins?.url])])
  const jiraSite = $derived(outputs.jira[0] ?? null)
  let outputsOpen = $state(untrack(() => panels[ws.id]?.outputs ?? false))
  function toggleOutputs() {
    outputsOpen = !outputsOpen
    promptsOpen = false
    routineOpen = false
  }

  // The side panel's widths (dragged by its edge; kept in this browser):
  // Outputs and the other lists, and a pull request.
  const savedW = (k: string, d: number) => { try { return Number(localStorage.getItem(k)) || d } catch { return d } }
  let panelW = $state(savedW('awak.panelW', 320))
  let prW = $state(savedW('awak.prW', 600))
  /** "Claude", "Codex" or "Antigravity": the agent this chat runs. */
  const who = $derived(agentName(ws.account))
  /** The panel's edge from the keyboard: ← wider, → narrower (it sits on the right). */
  function edgeKey(e: KeyboardEvent) {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
    e.preventDefault()
    const pr = !!itemTab && outputsOpen
    const most = Math.max(240, window.innerWidth - (window.innerWidth > 900 ? 300 : 0) - 44 - 320)
    const w = Math.min(most, Math.max(240, (pr ? prW : panelW) + (e.key === 'ArrowLeft' ? 24 : -24)))
    if (pr) prW = w
    else panelW = w
    try { localStorage.setItem('awak.panelW', String(panelW)); localStorage.setItem('awak.prW', String(prW)) } catch { /* private mode */ }
  }
  function grabEdge(e: PointerEvent) {
    e.preventDefault()
    const x0 = e.clientX
    const pr = !!itemTab && outputsOpen
    const w0 = pr ? prW : panelW
    // The chat keeps room (the window less the sidebar, the tabs and 320),
    // but a drag never makes the panel narrower than it was by itself.
    const most = Math.max(240, w0, window.innerWidth - (window.innerWidth > 900 ? 300 : 0) - 44 - 320)
    const move = (m: PointerEvent) => {
      const w = Math.min(most, Math.max(240, w0 + (x0 - m.clientX)))
      if (pr) prW = w
      else panelW = w
    }
    const up = () => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
      try { localStorage.setItem('awak.panelW', String(panelW)); localStorage.setItem('awak.prW', String(prW)) } catch { /* private mode */ }
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
  }

  // Pull requests, issues and tickets beside the chat: tabs next to Outputs (this chat's only).
  let itemTabs = $state<string[]>(untrack(() => panels[ws.id]?.tabs ?? []))
  let itemTab = $state<string | null>(untrack(() => panels[ws.id]?.tab ?? null))
  let prMenu = $state<{ url: string; x: number; y: number } | null>(null)
  // Each chat its own side panel: another chat's comes back as it was left.
  let panelFor = untrack(() => ws.id)
  $effect(() => {
    const id = ws.id
    untrack(() => {
      if (id === panelFor) return
      panels[panelFor] = { outputs: outputsOpen, prompts: promptsOpen, routine: routineOpen, tabs: itemTabs, tab: itemTab }
      const p = panels[id]
      outputsOpen = p?.outputs ?? false
      promptsOpen = p?.prompts ?? false
      routineOpen = p?.routine ?? false
      itemTabs = p?.tabs ?? []
      itemTab = p?.tab ?? null
      panelFor = id
    })
  })
  // Left with the page (another page, not another chat): kept too.
  $effect(() => () => untrack(() => { panels[panelFor] = { outputs: outputsOpen, prompts: promptsOpen, routine: routineOpen, tabs: itemTabs, tab: itemTab } }))
  /** A pull request, issue or ticket link in one form; null for any other link. */
  const prOf = (href: string): string | null => linkItem(href, itemSites)?.url ?? null
  const itemName = (u: string) => linkItem(u, itemSites)?.short ?? u
  function showItem(u: string) {
    if (!itemTabs.includes(u)) itemTabs = [...itemTabs, u]
    itemTab = u
    outputsOpen = true
    promptsOpen = false
    routineOpen = false
    prMenu = null
  }
  function closeItem(u: string) {
    itemTabs = itemTabs.filter((x) => x !== u)
    if (itemTab === u) itemTab = itemTabs.at(-1) ?? null
  }
  /** A click on a pull request, issue or ticket link opens it beside the
   * chat (Settings: or in the browser); a right-click offers both. */
  function linkClick(e: MouseEvent) {
    const a = (e.target as HTMLElement | null)?.closest?.('a[href]:not([data-browser])') as HTMLAnchorElement | null
    const u = a && prOf(a.href)
    if (!u || e.button !== 0 || e.metaKey || e.ctrlKey || s.settings?.items_in_browser) return
    e.preventDefault()
    showItem(u)
  }
  function linkMenu(e: MouseEvent) {
    const a = (e.target as HTMLElement | null)?.closest?.('a[href]') as HTMLAnchorElement | null
    const u = a && prOf(a.href)
    if (!u) return
    e.preventDefault()
    prMenu = { url: u, x: e.clientX, y: e.clientY }
  }

  // Paused at a budget: the chat's own pause, or its job's.
  const pausedJob = $derived(ws.job ? s.jobs.find((j) => j.id === ws.job && j.paused) : undefined)
  const pause = $derived(ws.budget_pause ?? pausedJob?.paused ?? null)
  /** What "Raise by" adds (as budget.rs Pause::step): half, at least $0.50, two digits. */
  function step(limit: number): number {
    const x = Math.max(limit * 0.5, 0.5)
    const p = Math.pow(10, Math.floor(Math.log10(x)) - 1)
    return Math.round(x / p) * p
  }
  function budgetAct(act: 'raise' | 'once' | 'stop') {
    const path = pausedJob ? `/api/jobs/${pausedJob.id}/budget` : `/api/workspaces/${ws.id}/budget`
    run(api('POST', path, { act }))
  }

  /** The Concierge's welcome (as concierge.rs greeting_from). */
  function greeting(): { title: string; lines: string[] } {
    const h = new Date().getHours()
    const hello = h >= 5 && h <= 11 ? 'Good morning' : h >= 12 && h <= 16 ? 'Good afternoon' : h >= 17 && h <= 21 ? 'Good evening' : 'Hello'
    const n = (k: number, one: string, many: string) => `${k} ${k === 1 ? one : many}`
    const lines: string[] = []
    const replies = s.replies.filter((r) => r.state === 'pending').length
    if (replies) lines.push(`${n(replies, 'reply waits', 'replies wait')} for your OK in Replies.`)
    const held = s.reviews.filter((r) => r.hold && !r.dismissed && r.state !== 'waiting_fix' && r.state !== 'waiting').length
    const watched = s.reviews.filter((r) => !r.dismissed && (r.state === 'waiting_fix' || r.state === 'waiting' || r.state === 'reviewing')).length
    if (held) lines.push(`${n(held, 'review needs', 'reviews need')} your OK to approve.`)
    if (watched) lines.push(`${n(watched, 'review is', 'reviews are')} under way or watched for fixes.`)
    const doing = s.jobs.filter((j) => j.column === 'doing').length
    const review = s.jobs.filter((j) => j.column === 'review').length
    if (doing) lines.push(`Your crew is on ${n(doing, 'job', 'jobs')}.`)
    if (review) lines.push(`${n(review, 'finished job waits', 'finished jobs wait')} for your review.`)
    const next = s.watches.map((w) => w.next).filter(Boolean).sort()[0]
    if (next) lines.push(`I look at Slack and Teams again at ${new Date(next as string).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}.`)
    lines.push(...outlookLines())
    if (!lines.length) lines.push('All quiet: nothing waits for you. Ask me anything about your work.')
    return { title: `${hello}. Welcome back.`, lines }
  }

  /** A message as shown (as gui/log.rs user_text): without the
   * <pasted_content> wrapper a terminal chat puts around a long paste, and
   * awak's "[from …] " label taken off as who sent it. */
  function userText(from: string | null | undefined, text: string): { from: string | null; text: string } {
    let t = text.trim()
    if (t.startsWith('<pasted_content')) {
      t = t.slice(t.indexOf('>') + 1)
      const close = t.lastIndexOf('</pasted_content')
      if (close >= 0) t = t.slice(0, close)
      t = t.trim()
    }
    let f = from ?? null
    const m = t.match(/^\[from ([^\]]+)\] /)
    if (m && (!f || f === m[1])) {
      f = m[1]
      t = t.slice(m[0].length)
    }
    return { from: f, text: t }
  }
  // awak's own long messages, opened on demand.
  let openMsgs = $state<Record<number, boolean>>({})

  /** Search in the chat: the items holding the words, the one shown (outlined). */
  let searchOpen = $state(false)
  let searchQ = $state('')
  let searchHit = $state(0)
  let searchBox = $state<HTMLInputElement>()
  function itemText(it: Item): string {
    switch (it.k) {
      case 'user':
      case 'text':
      case 'thinking':
      case 'sys':
        return it.text
      case 'tool':
        return `${it.block?.name ?? ''} ${JSON.stringify(it.block?.input ?? {})} ${typeof it.result?.content === 'string' ? it.result.content : JSON.stringify(it.result?.content ?? '')}`
      case 'perm':
        return JSON.stringify(it.req ?? {})
      case 'result':
        return JSON.stringify(it.ev ?? {})
      default:
        return (it as any).desc ?? ''
    }
  }
  const hits = $derived.by(() => {
    const q = searchQ.trim().toLowerCase()
    return q ? items.flatMap((it, i) => (itemText(it).toLowerCase().includes(q) ? [i] : [])) : []
  })
  async function openSearch() {
    searchOpen = true
    setTimeout(() => searchBox?.focus(), 0)
    // The whole chat, not only what is loaded (live events kept).
    const all: any[] = await api('POST', `/api/events/${ws.id}?limit=5000`)
    const last = all.length ? all[all.length - 1].seq : 0
    if (all.length > (s.events[ws.id]?.length ?? 0)) s.events[ws.id] = all.concat((s.events[ws.id] ?? []).filter((e) => e.seq > last))
  }
  function showHit() {
    const i = hits[searchHit]
    if (i === undefined) return
    stick = false
    scroller?.querySelector(`[data-s="${i}"]`)?.firstElementChild?.scrollIntoView({ block: 'center', behavior: 'smooth' })
  }
  function searchFor(q: string) {
    searchQ = q
    searchHit = Math.max(0, hits.length - 1)
    tick().then(showHit)
  }
  function nextHit(older: boolean) {
    const n = hits.length
    if (!n) return
    searchHit = older ? (searchHit + n - 1) % n : (searchHit + 1) % n
    showHit()
  }
  function onWindowKey(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault()
      openSearch()
    }
  }

  /** The Your prompts panel: every message you sent here, newest first, to find one and jump to it. */
  let promptsOpen = $state(untrack(() => panels[ws.id]?.prompts ?? false))
  let promptsFilter = $state('')
  let promptsBox = $state<HTMLInputElement>()
  function togglePrompts() {
    promptsOpen = !promptsOpen
    if (promptsOpen) {
      outputsOpen = false
      routineOpen = false
      try { localStorage.setItem('awak.outputs', '0') } catch { /* private mode */ }
      setTimeout(() => promptsBox?.focus(), 0)
    }
  }
  let flash = $state(-1)
  /** The chat item showing prompt k (the same text sent again later counts from the newest). */
  function itemOf(k: number): number {
    const text = stored[k]?.text
    const later = stored.slice(k + 1).filter((p) => p.text === text).length
    const hits = items.flatMap((it, i) => (it.k === 'user' && it.text === text ? [i] : [])).reverse()
    return hits[later] ?? -1
  }
  async function jumpTo(k: number) {
    let i = itemOf(k)
    if (i < 0 && stored[k]) {
      // Older than what is loaded: load the chat back to it.
      s.events[ws.id] = await api('POST', `/api/events/${ws.id}?from_seq=${stored[k].seq}`)
      await tick()
      i = itemOf(k)
    }
    if (i < 0) return
    scroller?.querySelector(`[data-i="${i}"]`)?.scrollIntoView({ block: 'start', behavior: 'smooth' })
    flash = i
    setTimeout(() => { if (flash === i) flash = -1 }, 1500)
    // A phone: the panel covers the chat, so get out of the way.
    if (window.innerWidth <= 640) promptsOpen = false
  }
  /** A file the chat wrote, from the machine awak runs on: an image opens, anything else downloads. */
  async function openWritten(path: string) {
    const r = await fetch(`/api/workspaces/${ws.id}/written`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path }),
    }).catch(() => null)
    if (!r?.ok) {
      toast({ ws: null, title: "Couldn't open the file", body: r ? await r.text() : 'awak did not answer' })
      return
    }
    const url = URL.createObjectURL(await r.blob())
    const a = document.createElement('a')
    a.href = url
    if ((r.headers.get('content-disposition') ?? '').startsWith('attachment')) a.download = path.split('/').pop() ?? 'file'
    else a.target = '_blank'
    a.click()
    setTimeout(() => URL.revokeObjectURL(url), 60_000)
  }

  /** The chat drafts a skill of what it did; it waits under Skills to be saved. */
  async function makeSkill() {
    const id = ws.id
    if ((await run(api('POST', `/api/workspaces/${id}/make-skill`, {}))) === undefined) return
    toast({ ws: null, title: 'Drafting a skill', body: 'The chat is drafting a skill of what it did. It shows under Knowledge → Skills, for you to save or discard.' })
  }

  async function copyPrompt(t: string) {
    try { await navigator.clipboard.writeText(t) } catch { /* not allowed */ }
  }

  /** Routine checks' quiet turns go to the Routine panel, not the chat. */
  const routine = $derived(splitRoutine(s.events[ws.id] ?? []))
  const mySchedules = $derived(s.schedules.filter((x) => x.workspace === ws.id && x.enabled))
  const myWatches = $derived(s.watches.filter((x) => x.workspace === ws.id))
  const routineTrouble = $derived(mySchedules.some((x) => x.last_error) || myWatches.some((x) => x.problem))
  let routineOpen = $state(untrack(() => panels[ws.id]?.routine ?? false))
  function toggleRoutine() {
    routineOpen = !routineOpen
    if (routineOpen) {
      outputsOpen = false
      promptsOpen = false
    }
  }
  const hhmm = (t: string | null | undefined) => (t ? new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : '')

  /** The chat, and the messages Claude has not read yet (shown after it). */
  const built = $derived.by(() => {
    const evs = routine.shown
    const out: Item[] = []
    const tools = new Map<string, { k: string; result?: any }>()
    const perms = new Map<string, Item & { k: 'perm' }>()
    const agents = new Map<string, Agent>()
    const byTask = new Map<string, Agent>()
    /** Messages Claude has not taken yet, by id. */
    const queued = new Map<string, Item & { k: 'user' }>()
    for (const ev of evs) {
      // A sub-agent's messages carry the id of the Agent call that started it.
      const into = (ev.parent_tool_use_id && agents.get(ev.parent_tool_use_id)?.children) || out
      switch (ev.type) {
        case 'awak_user': {
          // With an id, it waits until Claude says it took it (older messages have none).
          const ut = userText(ev.from, ev.text ?? '')
          const u: Item & { k: 'user' } = { k: 'user', text: ut.text, from: ut.from, queue: ev.uuid ? 'queued' : 'taken', uuid: ev.uuid, withClaude: ev.held === false, ts: ev.ts, account: ev.account }
          // Until Claude takes it, it waits below the chat.
          if (ev.uuid) queued.set(ev.uuid, u)
          else out.push(u)
          break
        }
        // Sent to Claude during one of its steps: read when it ends, no longer editable.
        case 'awak_sent': {
          const u = queued.get(ev.uuid)
          if (u) u.withClaude = true
          break
        }
        // Taken back to be edited: it was never sent.
        case 'awak_unqueued':
          queued.delete(ev.uuid)
          break
        case 'awak_taken': {
          // It joins the chat where Claude took it.
          const u = queued.get(ev.uuid)
          if (u) {
            u.queue = 'taken'
            out.push(u)
          }
          queued.delete(ev.uuid)
          break
        }
        case 'assistant':
          for (const b of ev.message?.content ?? []) {
            if (b.type === 'text' && b.text?.trim()) into.push({ k: 'text', text: b.text })
            else if (b.type === 'thinking' && b.thinking?.trim()) into.push({ k: 'thinking', text: b.thinking })
            else if (b.type === 'tool_use' && (b.name === 'Agent' || b.name === 'Task')) {
              const a: Agent = { k: 'agent', block: b, desc: b.input?.description ?? 'sub-agent', kind: b.input?.subagent_type ?? '', status: 'running', children: [], history: [] }
              agents.set(b.id, a)
              tools.set(b.id, a)
              into.push(a)
            } else if (b.type === 'tool_use') {
              const it = { k: 'tool' as const, block: b }
              tools.set(b.id, it)
              into.push(it)
            }
          }
          break
        case 'user':
          for (const b of Array.isArray(ev.message?.content) ? ev.message.content : []) {
            const t = b.type === 'tool_result' && tools.get(b.tool_use_id)
            if (t) t.result = b
          }
          break
        case 'system': {
          let a = byTask.get(ev.task_id) || (ev.tool_use_id && agents.get(ev.tool_use_id))
          // A task started some other way (e.g. a multi-agent step, as a code
          // review runs): its own card, in the main list.
          if (!a && ev.subtype === 'task_started' && ev.task_id) {
            a = { k: 'agent', block: { id: `task:${ev.task_id}`, input: {} }, desc: ev.description ?? 'task', kind: ev.subagent_type ?? taskKind(ev.task_type), command: ev.task_type === 'local_bash', status: 'running', children: [], history: [] }
            // A forked command ("/code-review"): its messages come as
            // "forked-command-code-review", when it is done.
            const name = !ev.tool_use_id && typeof ev.description === 'string' && ev.description.startsWith('/') ? ev.description.slice(1).split(/\s/)[0] : ''
            if (name) {
              a.fork = true
              agents.set(`forked-command-${name}`, a)
            }
            out.push(a)
          }
          if (!a) break
          if (ev.task_id) {
            a.taskId = ev.task_id
            byTask.set(ev.task_id, a)
          }
          if (ev.subtype === 'task_started') a.desc = ev.description || a.desc
          if (ev.subtype === 'task_progress') {
            a.progress = ev.description
            if (ev.description && a.history.at(-1) !== ev.description) a.history.push(ev.description)
            a.tokens = ev.usage?.total_tokens
            a.uses = ev.usage?.tool_uses
          }
          const st = ev.subtype === 'task_updated' ? ev.patch?.status : ev.subtype === 'task_notification' ? ev.status : null
          if (st) a.status = st === 'completed' ? 'completed' : st === 'failed' ? 'failed' : st === 'killed' || st === 'stopped' ? 'stopped' : a.status
          break
        }
        case 'awak_perm': {
          const it = { k: 'perm' as const, req: ev.request }
          perms.set(ev.request.request_id, it)
          out.push(it)
          break
        }
        case 'awak_perm_answer': {
          const p = perms.get(ev.request_id)
          if (p) p.decision = ev.decision
          break
        }
        case 'awak_concierge':
          out.push({ k: 'concierge', text: ev.text ?? '' })
          break
        case 'result':
          // Nothing left in the background (awak says "interim" otherwise):
          // no sub-agent of that turn still runs, even one whose end was
          // never seen (as gui/log.rs).
          if (ev.subtype !== 'interim') {
            const to = ev.is_error || ev.subtype === 'interrupted' ? 'stopped' : 'completed'
            for (const a of [...agents.values(), ...byTask.values()]) if (a.status === 'running') a.status = to
          }
          out.push({ k: 'result', ev })
          break
        case 'awak_init':
        case 'awak_exit':
          // Claude's process ended (or a new one started): its sub-agents and
          // background commands ended with it, though it never said so.
          for (const a of [...agents.values(), ...byTask.values()]) if (a.status === 'running') a.status = 'stopped'
          if (ev.type === 'awak_exit') {
            // Messages Claude had not read stay waiting: awak sends them to
            // the next Claude, or they are edited.
            out.push({ k: 'sys', text: ev.ok ? `${ev.agent ?? who} stopped` : `${ev.agent ?? who} exited with an error${ev.detail ? ` (${ev.detail})` : ''}`, err: !ev.ok })
            break
          }
          out.push({ k: 'sys', text: `${ev.agent ?? 'Claude'} started${ev.model ? ' · ' + ev.model : ''}` })
          break
        case 'awak_note':
          // awak quit under it (chat::note_cut_off): nothing of it runs on.
          if (ev.ended) for (const a of [...agents.values(), ...byTask.values()]) if (a.status === 'running') a.status = 'stopped'
          out.push({ k: 'sys', text: ev.text ?? '' })
          break
        case 'awak_stderr':
          out.push({ k: 'sys', text: ev.text, err: true })
          break
        case 'awak_clear':
          out.push({ k: 'sys', text: '— new conversation —' })
          break
      }
    }
    // In a stopped chat nothing runs, even when no event ever said it ended
    // (as Gui::log_of).
    if (ws.kind === 'chat' && ws.status === 'stopped') for (const a of [...agents.values(), ...byTask.values()]) if (a.status === 'running') a.status = 'stopped'
    return { out, waiting: [...queued.values()] }
  })
  const items = $derived(built.out)
  /** Your prompts in this chat, from awak's own list (the chat loads only its last events): fetched again as you send. */
  let stored = $state<{ text: string; seq: number }[]>([])
  const sentByYou = $derived((s.events[ws.id] ?? []).filter((e) => e.type === 'awak_user' && !e.from).length)
  $effect(() => {
    const id = ws.id
    void sentByYou
    api<{ text: string; seq: number }[]>('POST', `/api/workspaces/${id}/prompts`).then((r) => { if (id === ws.id) stored = r }).catch(() => {})
  })
  const myPrompts = $derived(stored.map((p, k) => ({ k, ...p })).reverse())
  /** When a prompt was sent: its seq is the time in microseconds. */
  function sentAt(seq: number): string {
    if (!seq || seq < 1.6e15) return ''
    const t = new Date(seq / 1000)
    const today = t.toDateString() === new Date().toDateString()
    return today ? t.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : t.toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })
  }
  const shownPrompts = $derived.by(() => {
    const words = promptsFilter.toLowerCase().split(/\s+/).filter(Boolean)
    return myPrompts.filter((p) => words.every((w) => p.text.toLowerCase().includes(w)))
  })
  const waiting = $derived(built.waiting)

  const draft = $derived(s.drafts[ws.id] ?? '')
  const pendingIds = $derived(new Set(ws.pending.map((p) => p.request_id)))

  function onScroll() {
    if (!scroller) return
    stick = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 80
  }

  $effect(() => {
    items.length
    draft
    if (stick) tick().then(() => scroller && (scroller.scrollTop = scroller.scrollHeight))
  })

  async function send(e?: Event) {
    e?.preventDefault()
    const t = text.trim()
    if (!t || sending) return
    sending = true
    try {
      await api('POST', `/api/workspaces/${ws.id}/send`, { text: t })
      text = ''
      stick = true
    } catch (err: any) {
      toast({ ws: null, title: "Couldn't send the message", body: err.message })
    } finally {
      sending = false
    }
  }

  /** A queued message back into the box to edit (its id, or the last). */
  async function editQueued(uuid?: string) {
    try {
      const r = await api<{ text: string }>('POST', `/api/workspaces/${ws.id}/queued`, { action: 'edit', uuid })
      text = text.trim() ? `${r.text}\n${text.trimEnd()}` : r.text
      box?.focus()
    } catch (err: any) {
      toast({ ws: null, title: "Couldn't edit the message", body: err.message })
    }
  }
  async function sendNow(uuid: string) {
    try {
      await api('POST', `/api/workspaces/${ws.id}/queued`, { action: 'send-now', uuid })
    } catch (err: any) {
      toast({ ws: null, title: "Couldn't send it now", body: err.message })
    }
  }

  /** Enter sends (also on the iPad); Shift+Enter starts a new line. Not while
   * an input method (Japanese, Chinese…) is composing: its Enter picks a word. */
  function onKey(e: KeyboardEvent) {
    if (sugg.length && !e.isComposing) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault()
        sel = (sel + (e.key === 'ArrowDown' ? 1 : sugg.length - 1)) % sugg.length
        return
      }
      if ((e.key === 'Tab' && !e.shiftKey) || (e.key === 'Enter' && !e.shiftKey)) {
        e.preventDefault()
        pick(sugg[sel])
        return
      }
      if (e.key === 'Escape') {
        e.preventDefault()
        sugg = []
        return
      }
    }
    // ↑ in an empty box: the last queued message back, to edit it.
    if (e.key === 'ArrowUp' && !text.trim() && waiting.length && !e.isComposing) {
      e.preventDefault()
      editQueued()
    } else if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) send(e)
    // Tab goes to Send. Safari (iPad, Mac) leaves buttons out of the Tab
    // order unless a setting is on, so move the focus explicitly.
    else if (e.key === 'Tab' && !e.shiftKey && !e.altKey && !e.metaKey && !e.ctrlKey) {
      e.preventDefault()
      sendBtn?.focus()
    }
  }
  let sendBtn: HTMLButtonElement | undefined = $state()
  let box: HTMLTextAreaElement | undefined = $state()
  // Opened (from the sidebar, say): the message box gets the cursor, to type
  // at once. Not on a touch screen, where that would pop the keyboard up.
  $effect(() => {
    void ws.id
    const touch = window.matchMedia?.('(pointer: coarse)').matches
    if (box && !touch) untrack(() => setTimeout(() => box?.focus({ preventScroll: true }), 0))
  })

  // Completion, like Claude Code's prompt: `/` at the start of the message
  // suggests commands and skills, `@` suggests paths in the folder.
  let sugg: string[] = $state([])
  let sel = $state(0)
  let tokStart = 0
  let tokEnd = 0
  let reqNo = 0
  /** The `/` or `@` token ending at the cursor (same rules as complete.rs). */
  function tokenAt(t: string, cur: number): [number, string] | null {
    const before = t.slice(0, cur)
    const m = /\S*$/.exec(before)!
    const tok = m[0]
    if (tok.startsWith('@') || (tok.startsWith('/') && !before.slice(0, m.index).trim())) return [m.index, tok]
    return null
  }
  async function suggest() {
    if (!box) return
    const n = ++reqNo
    const cur = box.selectionStart ?? 0
    const at = box.selectionEnd === cur ? tokenAt(text, cur) : null
    if (!at) {
      sugg = []
      return
    }
    tokStart = at[0]
    tokEnd = cur
    try {
      const r = await api<{ items: string[] }>('POST', `/api/workspaces/${ws.id}/complete`, { token: at[1] })
      if (n !== reqNo) return
      // Nothing to add when the only match is what is typed already.
      sugg = r.items.length === 1 && r.items[0] === at[1] ? [] : r.items
      sel = 0
    } catch {
      sugg = []
    }
  }
  function pick(item: string) {
    if (!box) return
    // A folder keeps completing; anything else ends with a space.
    const add = item.endsWith('/') ? item : item + ' '
    text = text.slice(0, tokStart) + add + text.slice(tokEnd)
    sugg = []
    const at = tokStart + add.length
    tick().then(() => {
      box?.focus()
      box?.setSelectionRange(at, at)
      if (add.endsWith('/')) suggest()
    })
  }

  /** Text typed to a running sub-agent, by its Agent call id. */
  let toAgent: Record<string, string> = $state({})
  /** Sub-agents whose message box is open (on a phone it opens on a tap). */
  let telling = $state<Record<string, boolean>>({})
  /** Claude Code has no way in to a sub-agent's conversation from outside:
   * the main agent passes the message on (SendMessage), as in the CLI. */
  async function messageAgent(a: Agent) {
    const t = (toAgent[a.block.id] ?? '').trim()
    if (!t) return
    const who = a.taskId ? `sub-agent ${a.taskId} ("${a.desc}")` : `the sub-agent "${a.desc}"`
    const msg = `[For ${who}] ${t}\n\n(Pass this on to that sub-agent with SendMessage, word for word; do not act on it yourself.)`
    try {
      await api('POST', `/api/workspaces/${ws.id}/send`, { text: msg })
      toAgent[a.block.id] = ''
    } catch (err: any) {
      toast({ ws: null, title: 'Not sent', body: err.message })
    }
  }

  let copied = $state(-1)
  /** Copies a reply as Markdown (the clipboard API needs HTTPS; fall back). */
  async function copy(text: string, i: number) {
    try {
      await navigator.clipboard.writeText(text)
    } catch {
      const ta = document.createElement('textarea')
      ta.value = text
      document.body.appendChild(ta)
      ta.select()
      document.execCommand('copy')
      ta.remove()
    }
    copied = i
    setTimeout(() => (copied = copied === i ? -1 : copied), 1500)
  }

  function ago(ms: number | null | undefined) {
    if (!ms) return ''
    const s = Math.round(ms / 1000)
    return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`
  }
  /** An MCP server's name as people know it: "plugin:slack:slack" is Slack. */
  function mcpName(n: string): string {
    const base = n.replace(/^claude\.ai /, '').split(':').pop() ?? n
    return base.includes('chrome') ? 'Claude in Chrome' : base.charAt(0).toUpperCase() + base.slice(1)
  }
  /** When something was sent: "14:32" today, else with the day. */
  function when(ts: string | undefined): string {
    if (!ts) return ''
    const d = new Date(ts)
    if (isNaN(d.getTime())) return ''
    const hm = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
    return d.toDateString() === new Date().toDateString() ? hm : `${d.toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' })} ${hm}`
  }
  // A Remote Control chat's permission, read off its terminal: answered here.
  let asking = $state<string | null>(null)
  $effect(() => {
    const waiting = ws.chat_view && ws.status === 'waiting'
    const id = ws.id
    void ws.activity
    if (!waiting) { asking = null; return }
    const t = setTimeout(async () => {
      const r = await api<{ text: string | null }>('POST', `/api/workspaces/${id}/asking`, {}).catch(() => null)
      if (ws.id === id) asking = r?.text ?? null
    }, 800)
    return () => clearTimeout(t)
  })
  async function answerPermission(allow: boolean) {
    const ok = await run(api('POST', `/api/workspaces/${ws.id}/permission`, { allow }))
    if (ok !== undefined) asking = null
  }
</script>

{#if header}<Header {ws} />{/if}

{#snippet entry(it: Item, i: number)}
    {#if it.k === 'user'}
      {@const a = attachments(it.text)}
      {@const folded = !!it.from && a.rest.length > 280 && !openMsgs[i]}
      <div class="user" class:flash={flash === i} data-i={i}>
        {#if it.from}<div class="from">from {it.from}</div>{/if}
        {#if a.files.length}
          <div class="atts">{#each a.files as f (f)}<Attachment path={f} />{/each}</div>
        {/if}
        {#if it.from && a.rest.length > 280}
          <div class="fold">{#if folded}<span class="muted">{(a.rest.split('\n').find((l) => l.trim()) ?? '').slice(0, 110)}…</span>{/if}<button class="small ghost" aria-expanded={!folded} onclick={() => (openMsgs[i] = !openMsgs[i])}>{folded ? 'Show all' : 'Hide'}</button></div>
        {/if}
        {#if !folded && (a.rest || !a.files.length)}
          <!-- Commands, @-files and links stand out; links open. -->
          <div class="bubble {it.queue}">{#each messageParts(a.rest, known) as p, k (k)}{#if p.kind === 'link'}<a href={p.text} target="_blank" rel="noopener noreferrer">{p.text}</a>{:else if p.kind === 'plain'}{p.text}{:else}<span class={p.kind}>{p.text}</span>{/if}{/each}</div>
        {/if}
        <!-- When it was sent, then where it is, as a messenger shows it: ⏳ waiting in awak, ✓ with Claude, ✓✓ read. -->
        <div class="foot">
        {#if it.account}<span class="sent-at" title="The account it went to">{it.account} ·</span>{/if}
        {#if it.ts}<span class="sent-at" title={new Date(it.ts).toLocaleString()}>{when(it.ts)}</span>{/if}
        {#if it.uuid}
          {#if it.queue === 'lost'}<div class="tick lost" title={`${who} isn't running; this sends when it starts again.`}>⏳ waits for {who}</div>
          {:else if it.queue === 'queued' && it.withClaude}<div class="tick sent" title={`With ${who}; read when its current step ends`}><svg viewBox="0 0 16 11" width="16" height="11" role="img" aria-label="sent"><path d="M1.5 6l3 3 7-7.5" /></svg></div>
          {:else if it.queue === 'queued'}<div class="tick waiting" title={`Waiting for ${who}'s next step; you can still edit it`}>⏳<span class="sr-only">waiting</span></div>
          {:else}<div class="tick read" title={`Read by ${who}`}><svg viewBox="0 0 16 11" width="16" height="11" role="img" aria-label="read"><path d="M1 6l3 3 7-7.5M6.5 8.3l.7.7 7-7.5" /></svg></div>{/if}
        {/if}
        </div>
      </div>
    {:else if it.k === 'text'}
      <div class="reply">
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <div class="md" onclick={linkClick} oncontextmenu={linkMenu}>{@html md(it.text, jiraSite)}</div>
        <button class="copy small ghost" onclick={() => copy(it.text, i)}>{copied === i ? 'Copied' : 'Copy'}</button>
        <!-- Reply drafts it names that wait for you: sent or ignored here. -->
        {#each s.replies.filter((r) => r.state === 'pending' && r.id.length >= 6 && it.text.includes(r.id)) as r (r.id)}
          <div class="draftcard">
            <div class="muted small">Reply to {r.from || 'the message'}{r.place ? ` in ${r.place}` : ''}:</div>
            <div>{r.text}</div>
            <div class="row">
              <button class="small primary" onclick={() => run(api('POST', `/api/replies/${r.id}/send`, { text: null }), "Couldn't send the reply")}>Send reply</button>
              <button class="small" onclick={() => run(api('POST', `/api/replies/${r.id}/discard`, {}), "Couldn't discard the reply")}>Discard</button>
              <button class="small ghost" onclick={() => go({ k: 'replies' })}>Edit in Replies</button>
            </div>
          </div>
        {/each}
      </div>
    {:else if it.k === 'concierge'}
      <!-- The Concierge's own word (awak's, not Claude's). -->
      <div class="csay"><img src="/api/avatar/concierge" alt="" /><i>{it.text}</i></div>
    {:else if it.k === 'thinking'}
      <details class="thinking"><summary>thinking</summary><pre>{it.text}</pre></details>
    {:else if it.k === 'tool'}
      {@const sum = toolSummary(it.block)}
      <details class="tool" class:err={it.result?.is_error}>
        <summary>
          <span class="tname">{it.block.name}</span>
          <span class="targ">{sum}</span>
          {#if !it.result}<span class="spin"></span>{/if}
        </summary>
        {#if it.block.name === 'Edit' && it.block.input?.old_string !== undefined}
          <pre class="diff"><span class="del">{it.block.input.old_string}</span><span class="add">{it.block.input.new_string}</span></pre>
        {:else if it.block.name === 'Write'}
          <pre>{it.block.input?.content}</pre>
        {:else if it.block.name !== 'Bash' && it.block.name !== 'Read'}
          <pre>{JSON.stringify(it.block.input, null, 2)}</pre>
        {/if}
        {#if it.result}
          <pre class="out">{typeof it.result.content === 'string'
              ? it.result.content
              : (it.result.content ?? []).map((c: any) => c.text ?? '').join('\n')}</pre>
        {/if}
      </details>
    {:else if it.k === 'perm'}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div onclick={linkClick} oncontextmenu={linkMenu}><Perm {ws} req={it.req} open={pendingIds.has(it.req.request_id)} decision={it.decision} site={jiraSite} /></div>
    {:else if it.k === 'result'}
      <div class="result" class:err={it.ev.is_error}>
        {it.ev.is_error
          ? it.ev.subtype === 'error_max_turns'
            ? 'stopped: hit the turn limit'
            : it.ev.subtype === 'error_during_execution'
              ? 'stopped: an error'
              : 'stopped'
          : it.ev.subtype === 'interrupted'
            ? 'stopped'
            : it.ev.subtype === 'interim'
            ? `still working: waiting for ${it.ev.background ?? 1} background task${(it.ev.background ?? 1) === 1 ? '' : 's'}`
            : 'done'}
        {#if it.ev.duration_ms}· {ago(it.ev.duration_ms)}{/if}
        {#if it.ev.account}<span title="The account this ran on">· {it.ev.account}</span>{/if}
        {#if it.ev.ts}<span title={new Date(it.ev.ts).toLocaleString()}>· {when(it.ev.ts)}</span>{/if}
      </div>
    {:else if it.k === 'sys'}
      <div class="sys" class:err={it.err}>{it.text}</div>
    {:else if it.k === 'agent'}
      <details class="agent {it.status}" class:cmd={it.command} open={it.status === 'running' && !it.command}>
        <summary>
          <span class="aicon">⎇</span>
          <span class="tname">{it.kind || 'Agent'}</span>
          <span class="targ">{it.desc}</span>
          <span class="astate">{it.status === 'running' ? (it.progress || (it.command ? '' : 'working…')) : it.status}</span>
          {#if it.uses || it.tokens}<span class="ameta">{it.uses ?? 0} tools · {Math.round((it.tokens ?? 0) / 1000)}k tokens</span>{/if}
          {#if it.status === 'running'}<span class="spin"></span>{/if}
        </summary>
        <div class="children">
          {#each it.children as c, j (j)}{@render entry(c, i * 1000 + j + 1)}{/each}
          {#if !it.children.length}
            {#each it.history as h}<div class="hist">· {h}</div>{:else}<div class="sys">{it.fork ? `${who} shows a forked command's steps when it finishes.` : it.command ? 'Runs in the background; its output goes to the agent.' : 'No steps yet.'}</div>{/each}
          {/if}
        </div>
        {#if it.status === 'running' && !readonly && !it.command}
          {#if !telling[it.block.id]}<button class="small ghost tellbtn" onclick={() => (telling[it.block.id] = true)}>✉ Message this sub-agent</button>{/if}
          <div class="tell" class:open={telling[it.block.id]}>
            <input placeholder="Message this sub-agent…" aria-label="Message this sub-agent" bind:value={toAgent[it.block.id]} onkeydown={(e) => e.key === 'Enter' && messageAgent(it)} />
            <button class="small" onclick={() => messageAgent(it)}>Send</button>
          </div>
        {/if}
      </details>
    {/if}
{/snippet}

<svelte:window onkeydown={onWindowKey} />
{#if searchOpen}
  <div class="searchbar" id="panel-search" role="search">
    <input
      bind:this={searchBox}
      value={searchQ}
      oninput={(e) => searchFor(e.currentTarget.value)}
      onkeydown={(e) => {
        if (e.key === 'Enter') nextHit(!e.shiftKey)
        if (e.key === 'Escape') searchOpen = false
      }}
      placeholder="Search this chat"
      aria-label="Search this chat"
      autocomplete="off"
    />
    <span class="muted small">{searchQ.trim() ? (hits.length ? `${searchHit + 1} of ${hits.length}` : 'no match') : ''}</span>
    <button class="small ghost" onclick={() => nextHit(true)} aria-label="Previous match">↑</button>
    <button class="small ghost" onclick={() => nextHit(false)} aria-label="Next match">↓</button>
    <button class="small ghost" onclick={() => (searchOpen = false)} aria-label="Close search">✕</button>
  </div>
{/if}
<div class="mainrow">
<div class="log" bind:this={scroller} onscroll={onScroll}>
  {#if isConcierge(ws)}
    {@const g = greeting()}
    <!-- The Concierge's welcome: awak's own words (no AI), from what waits. -->
    <div class="welcome">
      <div class="whead"><img src="/api/avatar/concierge" alt="" /><div><b>{g.title}</b><div class="muted small">Concierge · the inbox</div></div></div>
      {#each g.lines as l (l)}<div>• {l}</div>{/each}
    </div>
  {/if}
  {#each items as it, i (i)}<div class="sitem" class:hit={searchOpen && hits[searchHit] === i} data-s={i}>{@render entry(it, i)}</div>{/each}
  {#if draft}
    <div class="md streaming">{@html md(draft)}</div>
  {/if}
  {#if ws.status === 'working'}
    <div class="working"><span class="spin"></span> {ws.activity || 'Working…'}{#if ws.waiting_for}<button class="small ghost" onclick={() => run(api('POST', `/api/workspaces/${ws.id}/do/interrupt`), "Couldn't stop waiting")}>Stop waiting</button>{/if}</div>
  {/if}
  <!-- Waiting, but no Claude to read it (it stopped, or awak was closed): not delivered. -->
  {#each waiting as it, i (i)}
    {@const gone = ws.status === 'stopped' || ws.status === 'error'}
    {@render entry(gone ? { ...it, queue: 'lost' } : it, -1 - i)}
    {#if it.k === 'user' && it.uuid}
      <div class="qacts">
        {#if gone || !it.withClaude}<button class="small ghost" onclick={() => editQueued(it.uuid)} title="Back into the message box (↑ in an empty box takes the last)">Edit</button>{/if}
        {#if !gone && !it.withClaude}<button class="small ghost" onclick={() => sendNow(it.uuid!)} title={`Give it to ${who} now; it reads it at its next chance, nothing is stopped`}>Send now</button>{/if}
      </div>
    {/if}
  {/each}
  {#if items.length === 0 && !draft && waiting.length === 0}
    <div class="sys">Send a message to start {who} in <code>{ws.cwd}</code>.</div>
  {/if}
  <!-- Scrolled up: back to the latest message. -->
  {#if !stick}<button class="tolatest" title="Go to the latest message" aria-label="Go to the latest message" onclick={() => { stick = true; scroller?.scrollTo({ top: scroller.scrollHeight, behavior: 'smooth' }) }}>↓</button>{/if}
</div>
{#if outputsOpen}
  <!-- A focusable separator (a splitter): ← and → resize it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="pedge" role="separator" aria-orientation="vertical" aria-label="Panel width (← wider, → narrower)" aria-valuenow={itemTab && outputsOpen ? prW : panelW} aria-valuemin={240} aria-valuemax={2000} tabindex="0" onpointerdown={grabEdge} onkeydown={edgeKey} title="Drag to make the panel wider or narrower"></div>
  <!-- What the chat made: links by kind and the files it wrote; each opens. -->
  <!-- Not an <aside>: the app's drawer style (off-screen on a phone) would apply. -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
  <div class="outputs" id="panel-outputs" class:wide={!!itemTab} style="width:{itemTab ? prW : panelW}px" role="complementary" aria-label="Outputs" onclick={linkClick} oncontextmenu={linkMenu}>
    <div class="ohead">
      <span class="otabs">
        <button class="small" class:ghost={!!itemTab} onclick={() => (itemTab = null)}>Outputs</button>
        {#each itemTabs as u (u)}<span class="otab"><button class="small" class:ghost={itemTab !== u} onclick={() => (itemTab = u)}>{itemName(u)}</button><button class="small ghost x" onclick={() => closeItem(u)} aria-label="Close {itemName(u)}">✕</button></span>{/each}
      </span>
      <button class="small ghost" onclick={toggleOutputs} aria-label="Close outputs">✕</button>
    </div>
    {#if itemTab}
      {@const kind = linkItem(itemTab, itemSites)?.kind}
      {#if kind === 'issue'}<IssuePanel url={itemTab} site={jiraSite} />{:else if kind === 'ticket'}<TicketPanel url={itemTab} />{:else if kind === 'jenkins'}<JenkinsPanel url={itemTab} />{:else}<PrPanel url={itemTab} />{/if}
    {:else}
    {#if !outputs.asked.length && !outputs.links.length && !outputs.files.length}
      <p class="muted small">Links and files show here: the ones you give, and the pull requests, tickets, builds, artifacts, pages and files this chat makes.</p>
    {/if}
    <!-- The links you gave, then what the chat made or found. -->
    {#if outputs.asked.length}
      <h3 class="ogroup eyebrow">From you</h3>
      {#each outputs.asked as l (l.url)}<a class="out" href={l.url} target="_blank" rel="noopener noreferrer"><b>{l.label}</b><span>{l.url}</span></a>{/each}
      {#if outputs.links.length || outputs.files.length}<h3 class="ogroup eyebrow">From this chat</h3>{/if}
    {/if}
    {#each KINDS as [kind, title]}
      {@const links = outputs.links.filter((l) => l.kind === kind)}
      {#if links.length}
        <h4>{title}</h4>
        {#each links as l (l.url)}<a class="out" href={l.url} target="_blank" rel="noopener noreferrer"><b>{l.label}</b><span>{l.url}</span></a>{/each}
      {/if}
    {/each}
    {#if outputs.files.length}
      <h4>Files written</h4>
      {#each outputs.files as f (f)}<button class="out file" title="Open {f}" onclick={() => openWritten(f)}><b>{f.split('/').pop()}</b><span>{f}</span></button>{/each}
    {/if}
    {/if}
  </div>
{/if}
{#if prMenu}
  <!-- A PR link right-clicked: in awak, in the browser, or its link copied. -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="prmask" onclick={() => (prMenu = null)} oncontextmenu={(e) => { e.preventDefault(); prMenu = null }}></div>
  <div class="prmenu" role="menu" style="left:{prMenu.x}px;top:{prMenu.y}px">
    <button role="menuitem" onclick={() => showItem(prMenu!.url)}>Open {itemName(prMenu.url)} in awak</button>
    <a role="menuitem" href={prMenu.url} target="_blank" rel="noopener noreferrer" onclick={() => (prMenu = null)}>Open in the browser</a>
    <button role="menuitem" onclick={() => { navigator.clipboard?.writeText(prMenu!.url).catch(() => {}); prMenu = null; toast({ ws: null, title: 'Link copied', body: '' }) }}>Copy link</button>
  </div>
{/if}
{#if promptsOpen}
  <!-- A focusable separator (a splitter): ← and → resize it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="pedge" role="separator" aria-orientation="vertical" aria-label="Panel width (← wider, → narrower)" aria-valuenow={itemTab && outputsOpen ? prW : panelW} aria-valuemin={240} aria-valuemax={2000} tabindex="0" onpointerdown={grabEdge} onkeydown={edgeKey} title="Drag to make the panel wider or narrower"></div>
  <div class="outputs" id="panel-prompts" style="width:{panelW}px" role="complementary" aria-label="Your prompts">
    <div class="ohead"><h2 class="eyebrow">Your prompts</h2><button class="small ghost" onclick={togglePrompts} aria-label="Close your prompts">✕</button></div>
    <input class="pfind" bind:this={promptsBox} bind:value={promptsFilter} placeholder="Find…" aria-label="Find a prompt" autocomplete="off" />
    {#each shownPrompts as p (p.k)}
      <div class="prompt">
        <button class="ptext" onclick={() => jumpTo(p.k)} title="Show it in the chat">{#if sentAt(p.seq)}<span class="pwhen">{sentAt(p.seq)}</span>{/if}{p.text}</button>
        <button class="small ghost" onclick={() => copyPrompt(p.text)} title="Copy" aria-label="Copy">⧉</button>
      </div>
    {:else}
      <p class="muted small">{promptsFilter.trim() ? 'No prompt has those words.' : 'Nothing sent yet.'}</p>
    {/each}
    <!-- Out of the way at the bottom: what this chat worked out, kept as a skill. -->
    <button class="small ghost makeskill" onclick={makeSkill}
      title="The chat drafts a Claude Code skill (SKILL.md) of what worked here; you save it under Knowledge → Skills, for all projects or this one">Make a skill from this chat…</button>
  </div>
{/if}
{#if routineOpen}
  <!-- A focusable separator (a splitter): ← and → resize it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="pedge" role="separator" aria-orientation="vertical" aria-label="Panel width (← wider, → narrower)" aria-valuenow={itemTab && outputsOpen ? prW : panelW} aria-valuemin={240} aria-valuemax={2000} tabindex="0" onpointerdown={grabEdge} onkeydown={edgeKey} title="Drag to make the panel wider or narrower"></div>
  <!-- Routine checks on this chat (schedules, watches) and their recent runs; quiet ones are listed here, not in the chat. -->
  <div class="outputs" id="panel-routine" style="width:{panelW}px" role="complementary" aria-label="Routine checks">
    <div class="ohead"><h2 class="eyebrow">Routine checks</h2><button class="small ghost" onclick={toggleRoutine} aria-label="Close routine checks">✕</button></div>
    {#each mySchedules as x (x.id)}
      <div class="rcheck"><div class="rline"><span class="rdot" class:bad={!!x.last_error}>●</span><b>{x.name}</b><span class="grow"></span><span class="muted small">{cronWords(x.cron)}</span></div>
        <div class="muted small">{x.last_run ? `last ${hhmm(x.last_run)}` : 'not run yet'}{x.next_run ? ` · next ${hhmm(x.next_run)}` : ''}</div>
        {#if x.last_error}<div class="small rbad">{x.last_error}</div>{/if}</div>
    {/each}
    {#each myWatches as x (x.name)}
      <div class="rcheck"><div class="rline"><span class="rdot" class:bad={!!x.problem}>●</span><b>{x.name.replace(/^watch: /, '')}</b><span class="grow"></span><span class="muted small">{x.every ? `every ${x.every} min · ` : ''}no AI</span></div>
        <div class="muted small">{x.checking ? 'checking now…' : x.last ? `last ${hhmm(x.last)}` : 'not looked yet'}{x.next ? ` · next ${hhmm(x.next)}` : ''}</div>
        {#if x.problem}<div class="small rbad">{x.problem}</div>{/if}</div>
    {/each}
    {#if !mySchedules.length && !myWatches.length}<p class="muted small">No routine checks on this chat.</p>{/if}
    <h3 class="ogroup eyebrow">Recent runs</h3>
    {#if routine.running}<div class="rrun"><span class="muted small">now · {routine.running.replace(/^schedule /, '')}</span><span class="muted small">running…</span></div>{/if}
    {#each routine.runs.slice(-30).reverse() as r, i (i)}
      <div class="rrun"><div class="rline"><span class="muted small">{hhmm(r.at)} · {r.from.replace(/^schedule /, '')}</span><span class="grow"></span><span class="small" class:found={!r.quiet} class:muted={r.quiet}>{r.quiet ? 'quiet' : 'in the chat'}</span></div>
        <div class="small" class:muted={r.quiet}>{r.text}</div></div>
    {:else}
      {#if !routine.running}<p class="muted small">None yet.</p>{/if}
    {/each}
  </div>
{/if}
<!-- Tabs on the right edge, each opening a panel beside them. -->
<div class="sidetabs" role="group" aria-label="Panels">
  <button class="vtab" class:on={outputsOpen} aria-expanded={outputsOpen} aria-controls={outputsOpen ? 'panel-outputs' : undefined} onclick={toggleOutputs} title="Links and files this chat made">
    Outputs{outputs.asked.length + outputs.links.length + outputs.files.length ? ` · ${outputs.asked.length + outputs.links.length + outputs.files.length}` : ''}
  </button>
  <button class="vtab" class:on={searchOpen} aria-expanded={searchOpen} aria-controls={searchOpen ? 'panel-search' : undefined} onclick={() => (searchOpen ? (searchOpen = false) : openSearch())} title="Search this chat (Ctrl/Cmd+F)">Search</button>
  <button class="vtab" class:on={promptsOpen} aria-expanded={promptsOpen} aria-controls={promptsOpen ? 'panel-prompts' : undefined} onclick={togglePrompts} title="Your prompts in this chat: find one and jump to it">
    Prompts{myPrompts.length ? ` · ${myPrompts.length}` : ''}
  </button>
  <button class="vtab" class:on={routineOpen} class:trouble={routineTrouble} aria-expanded={routineOpen} aria-controls={routineOpen ? 'panel-routine' : undefined} onclick={toggleRoutine} title="Routine checks: schedules and watches, and how their runs went">
    Routine{mySchedules.length + myWatches.length ? ` · ${mySchedules.length + myWatches.length}` : ''}
  </button>
</div>
</div>

{#if ws.chat_view && ws.status === 'waiting'}
  <!-- Remote Control: its question or permission is in the terminal and on the phone. -->
  <div class="switchbar">
    <b>{ws.activity || `${who} is waiting for you`}</b>
    {#if asking}
      <pre class="asking">{asking}</pre>
      <div class="row"><button class="primary small" onclick={() => answerPermission(true)}>Allow</button><button class="small" onclick={() => answerPermission(false)}>Deny</button><button class="small ghost" onclick={() => (s.showTerminal[ws.id] = true)}>Show terminal</button></div>
    {:else}
      <div class="muted small">Answer it in the Claude app on your phone, or in this chat's terminal.</div>
      <button class="primary small" onclick={() => (s.showTerminal[ws.id] = true)}>Show terminal</button>
    {/if}
  </div>
{/if}
{#if ws.moving_to}
  <!-- Switching account, step by step. -->
  <div class="switchbar">
    <b><span class="spin"></span> Switching this chat from {accountName(ws.account)} to {accountName(ws.moving_to)}</b>
    <ol>
      <li class="now">Compacting the conversation on {accountName(ws.account)}, so {accountName(ws.moving_to)} starts from a summary</li>
      <li>Moving it to {accountName(ws.moving_to)}</li>
      <li>Carrying on there (your queued messages go next)</li>
    </ol>
  </div>
{/if}
{#if ws.mcp_issues?.length}
  <!-- Servers its Claude could not use (Slack signed out, Claude in Chrome not there), and how to connect them. -->
  <div class="mcpbar">
    {#each ws.mcp_issues as [name, status] (name)}
      {@const shown = mcpName(name)}
      {@const acct = accountName(ws.account)}
      <div>
        <b>{name.startsWith('claude.ai ') ? `${shown} (a claude.ai connector) is not connected for ${acct}` : status === 'needs-auth' ? `${shown} is not signed in on ${acct}` : status === 'missing' ? `${shown} is not connected` : `${shown} could not start on ${acct}`}</b>
        <div class="muted small">{name.startsWith('claude.ai ')
          ? `Open claude.ai's connector settings signed in as the ${acct} account, connect ${shown} there, then send your message again.`
          : status === 'missing'
          ? 'In Chrome: install the Claude in Chrome extension (Get Claude in Chrome), sign in to it with the same Claude account, and keep Chrome open. Then send your message again.'
          : status === 'needs-auth'
            ? `Connect opens Claude for ${acct} and types /mcp: choose ${shown}, press Authenticate, and finish the sign-in in the browser. Then send your message again.`
            : `Connect opens Claude for ${acct} and types /mcp, where ${shown} shows why (often a sign-in to renew: choose it and Authenticate).`}</div>
      </div>
    {/each}
    <div class="row">
      {#if ws.mcp_issues.some(([n]) => !n.includes('chrome') && !n.startsWith('claude.ai '))}
        <button class="primary small" onclick={async () => { const t = await run(api<Ws>('POST', `/api/workspaces/${ws.id}/mcp`, { connect: true }), "Couldn't open the connection"); if (t) go({ k: 'ws', id: t.id }) }}>Connect…</button>
      {/if}
      {#if ws.mcp_issues.some(([n]) => n.includes('chrome'))}<a class="btnlink small" href="https://claude.ai/chrome" target="_blank" rel="noopener noreferrer">Get Claude in Chrome</a>{/if}
      {#if ws.mcp_issues.some(([n]) => n.startsWith('claude.ai '))}<a class="btnlink small" href="https://claude.ai/settings/connectors" target="_blank" rel="noopener noreferrer">claude.ai connectors</a>{/if}
      <button class="ghost small" onclick={() => run(api('POST', `/api/workspaces/${ws.id}/mcp`, { connect: false }))}>Not now</button>
    </div>
  </div>
{/if}
{#if pause}
  <!-- Paused at a budget: what it reached, and the way on (a job's chat acts on its job). -->
  <div class="trustbar budgetbar">
    <span>
      <b class="paused">Paused: {pause.what} of {usd(pause.limit)} reached (used {usd(pause.used)})</b><br />
      <span class="muted small">It starts nothing new until you raise it{pause.scope === 'day' || pause.scope.startsWith('crew:') ? ' (for today)' : ''}, let it go on once, or stop it.{pause.held?.length ? ` ${pause.held.length === 1 ? 'One message waits' : `${pause.held.length} messages wait`} for it.` : ''}</span>
    </span>
    <button class="primary small" onclick={() => budgetAct('raise')}>Raise by {usd(step(pause.limit))}</button>
    <button class="small" onclick={() => budgetAct('once')}>Continue once</button>
    <button class="ghost small" onclick={() => budgetAct('stop')}>Stop</button>
  </div>
{/if}
{#if ws.ask_trust}
  <!-- Claude ignores this folder's own settings until its account trusts it (a dialog -p never shows). -->
  <div class="trustbar">
    <span>{who} does not trust <code>{shortPath(ws.cwd)}</code> for {accountName(ws.account)}, so it ignores this folder's own settings (allowed commands, MCP servers).</span>
    <button class="primary small" onclick={() => run(api('POST', `/api/workspaces/${ws.id}/trust-folder`, { accept: true }), "Couldn't trust the folder")}>Trust folder</button>
    <button class="ghost small" onclick={() => run(api('POST', `/api/workspaces/${ws.id}/trust-folder`, { accept: false }))}>Not now</button>
  </div>
{/if}
{#if running.length}
  <div class="running" role="region" aria-label="Running now">
    <button class="ghost runbtn" aria-expanded={runOpen} aria-controls="running-list" onclick={() => (runPick = !runOpen)}>
      <span aria-hidden="true">{runOpen ? '▾' : '▸'}</span>
      <span class="eyebrow">Running now · {running.length}</span>
      {#if !runOpen}<span class="rlast">{running[running.length - 1].a.desc}</span>{/if}
    </button>
    {#if runOpen}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (it scrolls: the keyboard needs it) -->
    <div class="rlist" id="running-list" tabindex="0" role="group" aria-label="What is running">
    {#each running as { a, depth }}
      <div class="rline" style:padding-left="{Math.min(depth, 4) * 16}px">
        <span class="rmark">{depth ? '↳' : '⎇'}</span>
        <b>{a.kind}</b>
        <span class="rdesc">{a.desc}</span>
        <span class="rdoing">{a.progress || (a.command ? '' : 'working…')}</span>
        {#if a.uses || a.tokens}<span class="rmeta">{a.uses ?? 0} tools · {Math.round((a.tokens ?? 0) / 1000)}k</span>{/if}
      </div>
    {/each}
    </div>
    {/if}
  </div>
{/if}

{#if !readonly}
<!-- Not a <form>, and marked as no-autofill: Chrome on iPad shows its
     AutoFill bar (passwords, cards, addresses) over form fields, covering
     the message box. -->
{#if sugg.length}
  <ul class="sugg" role="listbox" aria-label="Suggestions">
    {#each sugg as item, i}
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <li role="option" aria-selected={i === sel} class:on={i === sel} onmousedown={(e) => { e.preventDefault(); pick(item) }}>{item}</li>
    {/each}
    <li class="hint" aria-hidden="true">↑↓ to choose · Tab or Enter to insert · Esc to close</li>
  </ul>
{/if}
{#if composing.length}
  <div class="composing">
    {#each composing as f (f)}
      <span class="att-wrap"><Attachment path={f} /><button type="button" class="small ghost" title="Take it out" onclick={() => unattach(f)}>✕</button></span>
    {/each}
  </div>
{/if}
<div class="composer" role="group" aria-label="Message">
  <button type="button" class="ghost attach" onclick={() => pickFiles(box)} title="Attach files (or paste / drop them in the message)" aria-label="Attach files">📎</button>
  <textarea
    bind:value={text}
    bind:this={box}
    use:attachable
    onkeydown={onKey}
    oninput={suggest}
    onclick={suggest}
    onblur={() => setTimeout(() => (sugg = []), 150)}
    enterkeyhint="send"
    name="awak-message"
    autocomplete="off"
    aria-autocomplete="none"
    data-form-type="other"
    data-lpignore="true"
    data-1p-ignore
    rows="2"
    placeholder={ws.status === 'working' ? 'Queue a message…' : `Message ${wsTitle(ws)}…`}
    aria-label={`Message ${wsTitle(ws)}`}
  ></textarea>
  <!-- Not `disabled`: a disabled button cannot take focus, so Tab could not
       reach it; an empty message is ignored instead. -->
  <button type="button" class="primary" bind:this={sendBtn} onclick={send} aria-disabled={!text.trim() || sending} class:dim={!text.trim() || sending}>Send</button>
</div>
{#if tokensLine(ws)}<div class="statusline muted">{ws.context_tokens ? `${kTokens(ws.context_tokens)} in context · ` : ''}{tokensLine(ws)}</div>{/if}
{/if}

<style>
  .rcheck, .rrun { display: flex; flex-direction: column; gap: 2px; padding: 6px 0; border-top: 1px solid var(--border); }
  .rline { display: flex; align-items: center; gap: 6px; }
  .rdot { color: var(--green); font-size: var(--fs-xs); }
  .rdot.bad, .rbad { color: var(--orange); }
  .found { color: var(--blue); }
  .vtab.trouble { color: var(--orange); }
  .statusline {
    font-size: var(--fs-xs);
    padding: 0 14px 6px;
    text-align: center;
  }
  .mainrow {
    flex: 1;
    display: flex;
    min-height: 0;
    position: relative;
  }
  .outputs {
    width: 320px;
    flex: none;
    overflow-y: auto;
    padding: 10px 12px;
    background: var(--panel);
    border-left: 1px solid var(--border);
    font-size: 13px;
  }
  .ohead {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 6px;
    color: var(--muted);
    font-size: var(--fs-xs);
    margin-bottom: 6px;
  }
  .otabs {
    display: flex;
    flex-wrap: wrap;
    gap: 2px;
    align-items: center;
  }
  .otab {
    display: inline-flex;
    align-items: center;
  }
  .otab .x {
    padding: 2px 4px;
    font-size: var(--fs-xs);
  }
  .pedge {
    width: 6px;
    flex: none;
    cursor: col-resize;
    background: var(--border);
    touch-action: none;
  }
  .pedge:hover,
  .pedge:focus-visible {
    background: var(--accent);
  }
  .prmask {
    position: fixed;
    inset: 0;
    z-index: 30;
  }
  .prmenu {
    position: fixed;
    z-index: 31;
    display: flex;
    flex-direction: column;
    min-width: 220px;
    padding: 4px;
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: 0 8px 24px var(--shadow-pop);
  }
  .prmenu button,
  .prmenu a {
    text-align: left;
    padding: 6px 10px;
    border: 0;
    border-radius: 5px;
    background: none;
    color: var(--fg);
    font-size: 13px;
    text-decoration: none;
  }
  .prmenu button:hover,
  .prmenu a:hover {
    background: var(--accent);
    color: var(--on-accent);
  }
  .ogroup {
    margin: 12px 0 2px;
    color: var(--muted);
    font-size: var(--fs-xs);
    font-weight: 400;
  }
  .ohead h2 {
    font: inherit;
    margin: 0;
  }
  .outputs h4 {
    margin: 12px 0 4px;
    font-size: var(--fs-sm);
  }
  .out {
    display: flex;
    flex-direction: column;
    padding: 4px 6px;
    border-radius: 6px;
    text-decoration: none;
    color: var(--fg);
    min-width: 0;
  }
  a.out b {
    color: var(--blue);
    font-weight: 500;
  }
  .out span {
    color: var(--muted);
    font-size: var(--fs-xs);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  a.out:hover,
  button.out:hover {
    background: var(--panel2);
  }
  button.out {
    width: 100%;
    text-align: left;
    align-items: flex-start;
    background: none;
    border: none;
    font: inherit;
    cursor: pointer;
  }
  button.out b {
    color: var(--blue);
    font-weight: 500;
  }
  .makeskill {
    margin-top: 12px;
    width: 100%;
    border-top: 1px solid var(--border);
    border-radius: 0;
    padding-top: 10px;
  }
  .pfind {
    width: 100%;
    margin: 4px 0 8px;
  }
  .prompt {
    display: flex;
    align-items: flex-start;
    gap: 2px;
  }
  .ptext {
    flex: 1;
    min-width: 0;
    text-align: left;
    background: transparent;
    border: 0;
    border-radius: 6px;
    padding: 5px 6px;
    color: var(--fg);
    font-size: var(--fs-sm);
    white-space: normal;
    overflow: hidden;
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow-wrap: anywhere;
  }
  .ptext:hover {
    background: var(--panel2);
  }
  .user.flash .bubble {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .sidetabs {
    flex: none;
    width: 33px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 8px 2px;
    background: var(--panel);
    border-left: 1px solid var(--border);
  }
  .vtab {
    writing-mode: vertical-rl;
    min-width: 28px;
    padding: 10px 4px;
    font-size: var(--fs-xs);
    background: transparent;
    border: 1px solid transparent;
    border-radius: 6px;
    color: var(--muted);
  }
  .vtab:hover,
  .vtab.on {
    background: var(--panel2);
    border-color: var(--border);
    color: var(--fg);
  }
  /* A phone: the panel covers the chat (the tabs stay). */
  @media (max-width: 640px) {
    .outputs {
      position: absolute;
      inset: 0 33px 0 0;
      /* Over its dragged width: here it covers the chat. */
      width: auto !important;
      z-index: 5;
    }
    .pedge {
      display: none;
    }
    .sidetabs {
      width: 33px;
    }
  }
  .tolatest {
    position: sticky;
    bottom: 12px;
    align-self: flex-end;
    margin-top: auto;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    font-size: 18px;
    font-weight: 700;
    background: var(--panel);
    border: 1px solid var(--border);
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.4);
    z-index: 2;
  }
  .draftcard {
    margin-top: 8px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--panel);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .draftcard .row {
    display: flex;
    gap: 6px;
  }
  .welcome {
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    background: var(--panel2);
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .whead {
    display: flex;
    gap: 10px;
    align-items: center;
    margin-bottom: 4px;
  }
  .whead img {
    width: 40px;
    height: 40px;
    border-radius: 50%;
  }
  .csay {
    display: flex;
    gap: 8px;
    align-items: center;
    color: var(--muted);
  }
  .csay img {
    width: 22px;
    height: 22px;
    border-radius: 50%;
  }
  .fold {
    display: flex;
    gap: 6px;
    align-items: center;
    max-width: 640px;
    font-size: 13px;
  }
  .searchbar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px max(16px, calc((100% - 860px) / 2));
    border-bottom: 1px solid var(--border);
  }
  .searchbar input {
    flex: 1;
    min-width: 0;
  }
  /* Each item, for Search: no box of its own, so the log's layout stays. */
  .sitem {
    display: contents;
  }
  .sitem.hit > :global(*) {
    outline: 2px solid var(--accent);
    outline-offset: 4px;
    border-radius: 8px;
  }
  .log {
    flex: 1;
    overflow-y: auto;
    padding: 16px max(16px, calc((100% - 860px) / 2));
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .user {
    align-self: flex-end;
    max-width: 85%;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
  }
  .from {
    font-size: var(--fs-xs);
    color: var(--purple);
    text-align: right;
    margin-bottom: 2px;
  }
  .composing {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 6px max(16px, calc((100% - 860px) / 2)) 0;
    background: var(--panel);
    border-top: 1px solid var(--border);
  }
  .att-wrap {
    display: inline-flex;
    align-items: flex-start;
  }
  .qacts {
    align-self: flex-end;
    display: flex;
    gap: 4px;
    margin-top: -6px;
  }
  .tick {
    font-size: var(--fs-xs);
    margin-top: 2px;
    color: var(--muted);
  }
  .tick.waiting {
    color: var(--orange);
  }
  .tick.read {
    color: var(--blue);
  }
  .tick.lost {
    color: var(--red);
  }
  .bubble.lost {
    border-color: var(--red);
  }
  .bubble .command {
    color: var(--accent);
    font-weight: 600;
  }
  .bubble .mention {
    color: var(--purple);
  }
  .bubble a {
    color: var(--blue);
  }
  .bubble {
    background: var(--panel2);
    border: 1px solid var(--border);
    border-radius: 12px 12px 2px 12px;
    padding: 8px 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .md {
    overflow-wrap: anywhere;
    line-height: 1.55;
  }
  .md :global(pre) {
    background: var(--panel);
    padding: 10px;
    border-radius: 6px;
    overflow-x: auto;
  }
  .md :global(p) {
    margin: 0.4em 0;
  }
  .md :global(table) {
    border-collapse: collapse;
  }
  .md :global(td),
  .md :global(th) {
    border: 1px solid var(--border);
    padding: 3px 8px;
  }
  .reply {
    position: relative;
  }
  .copy {
    float: right;
    margin: -4px 0 0 8px;
    color: var(--muted);
    min-height: 24px;
    padding: 2px 8px;
    font-size: var(--fs-xs);
  }
  .streaming {
    opacity: 0.85;
  }
  details {
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--panel);
    font-size: 13px;
  }
  details.err {
    border-color: var(--danger-border);
  }
  summary {
    padding: 6px 10px;
    cursor: pointer;
    display: flex;
    gap: 8px;
    align-items: center;
    overflow: hidden;
  }
  .tname {
    color: var(--accent);
    font-weight: 600;
    flex: none;
  }
  .targ {
    color: var(--muted);
    font-family: var(--mono);
    font-size: var(--fs-xs);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  details pre {
    margin: 0;
    padding: 8px 10px;
    border-top: 1px solid var(--border);
    max-height: 360px;
    overflow: auto;
    font-size: var(--fs-xs);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .diff span {
    display: block;
  }
  .del {
    background: var(--diff-del-bg);
    color: var(--diff-del-fg);
  }
  .add {
    background: var(--diff-add-bg);
    color: var(--diff-add-fg);
  }
  .out {
    color: var(--muted);
  }
  .thinking summary {
    color: var(--muted);
    font-style: italic;
  }
  .result,
  .sys {
    font-size: var(--fs-xs);
    color: var(--muted);
    text-align: center;
    white-space: pre-wrap;
  }
  .result.err,
  .sys.err {
    color: var(--red);
  }
  .working {
    color: var(--blue);
    font-size: 13px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .composer {
    display: flex;
    gap: 8px;
    padding: 10px max(12px, calc((100% - 860px) / 2));
    padding-bottom: max(10px, env(safe-area-inset-bottom));
    border-top: 1px solid var(--border);
    background: var(--panel);
  }
  /* An empty message: looks disabled (but keeps focus; see the Send button). */
  .composer button.primary.dim {
    background: var(--panel2);
    border-color: var(--border);
    color: var(--muted);
    cursor: not-allowed;
  }
  .composer button:focus-visible {
    outline: 2px solid var(--fg);
    outline-offset: 2px;
  }
  .sugg {
    list-style: none;
    margin: 0 max(12px, calc((100% - 860px) / 2)) -1px;
    padding: 4px;
    max-height: 40vh;
    overflow-y: auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-bottom: none;
    border-radius: 8px 8px 0 0;
    font-family: var(--mono);
    font-size: 13px;
  }
  .sugg li {
    padding: 5px 10px;
    border-radius: 6px;
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sugg li.on {
    background: var(--accent);
    color: var(--on-accent);
  }
  .sugg li.hint {
    cursor: default;
    opacity: 0.55;
    font-family: inherit;
    font-size: var(--fs-xs);
    padding-top: 6px;
  }
  .atts {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: flex-start;
    gap: 6px;
    margin-bottom: 4px;
  }
  .running {
    border-top: 1px solid var(--border);
    background: var(--panel);
    padding: 2px max(12px, calc((100% - 860px) / 2));
    font-size: var(--fs-sm);
  }
  .running .runbtn { display: flex; gap: 6px; align-items: center; width: 100%; min-width: 0; padding: 2px 4px; border-color: transparent; color: var(--muted); font-size: var(--fs-xs); font-weight: 400; text-align: left; white-space: nowrap; }
  .running .rlast { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; font-size: var(--fs-sm); color: var(--fg); }
  .running .rlist { max-height: min(150px, 25vh); overflow-y: auto; padding: 0 4px; }
  .running .rline { display: flex; gap: 6px; align-items: baseline; min-width: 0; white-space: nowrap; }
  .running .rmark { color: var(--blue); }
  .running b { color: var(--accent); }
  .running .rdesc { flex: 0 1 auto; overflow: hidden; text-overflow: ellipsis; max-width: 40%; }
  .running .rdoing { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; color: var(--blue); }
  .running .rmeta { color: var(--muted); font-size: var(--fs-xs); }
  .agent {
    border: 1px solid var(--border);
    border-left: 3px solid var(--blue);
    border-radius: 8px;
    margin: 6px 0;
    background: var(--panel);
  }
  .agent.completed { border-left-color: var(--green); }
  .agent.failed, .agent.stopped { border-left-color: var(--red); }
  .agent > summary {
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 6px 10px;
    cursor: pointer;
    font-size: 13px;
    flex-wrap: wrap;
  }
  /* A command: one line, its spinner says it runs. */
  .agent.cmd > summary { flex-wrap: nowrap; }
  .agent.cmd .targ { flex: 1; min-width: 0; }
  .agent.cmd .astate { flex: none; }
  .agent .astate { color: var(--muted); flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .agent .ameta { color: var(--muted); font-size: var(--fs-xs); }
  .agent .children { padding: 4px 10px 8px 18px; border-top: 1px solid var(--border); }
  .agent .hist { color: var(--muted); font-size: var(--fs-sm); padding: 1px 0; }
  .agent .tell { display: flex; gap: 6px; padding: 0 10px 10px 18px; }
  .agent .tell input { flex: 1; min-width: 0; }
  .agent .tellbtn { display: none; }
  /* A phone: nested cards keep their width (smaller insets). */
  @media (max-width: 640px) {
    .agent > summary { padding: 6px 8px; gap: 6px; }
    .agent .children { padding: 4px 4px 6px 6px; }
    .agent .tell { padding: 0 6px 8px 6px; }
    /* One box per running sub-agent is too much here: a tap opens it. */
    .agent .tell:not(.open) { display: none; }
    .agent .tellbtn { display: block; margin: 0 6px 6px 6px; }
    .agent { margin: 4px 0; }
    /* One line each: what it does now is on its card. */
    .running .rdesc { max-width: none; flex: 1 1 0; min-width: 0; }
    .running .rdoing, .running .rmeta { display: none; }
  }
  .attach {
    align-self: flex-end;
    padding: 8px 6px;
    font-size: 18px;
    line-height: 1;
  }
  textarea {
    flex: 1;
    resize: none;
    min-height: 44px;
    max-height: 40vh;
    field-sizing: content;
  }
  .trustbar {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding: 8px 16px;
    background: var(--panel2);
    border-top: 1px solid var(--orange);
    font-size: 13px;
  }
  .trustbar span {
    flex: 1;
    min-width: 200px;
  }
  .budgetbar .paused {
    color: var(--orange);
  }
  .foot {
    display: flex;
    gap: 6px;
    align-items: center;
    justify-content: flex-end;
  }
  .sent-at {
    font-size: var(--fs-xs);
    color: var(--muted);
  }
  .switchbar {
    padding: 8px 16px;
    background: var(--panel2);
    border-top: 1px solid var(--orange);
    font-size: 13px;
  }
  .switchbar b {
    color: var(--orange);
  }
  .switchbar ol {
    margin: 4px 0 0;
    padding-left: 20px;
    color: var(--muted);
  }
  .switchbar li.now {
    color: var(--fg);
  }
  .mcpbar {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 16px;
    background: var(--panel2);
    border-top: 1px solid var(--orange);
    font-size: 13px;
  }
  .mcpbar b {
    color: var(--orange);
  }
  .mcpbar .row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .tick svg path {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.6;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .pwhen { display: block; font-size: var(--fs-xs); color: var(--muted); }
  .asking { white-space: pre-wrap; font-size: var(--fs-sm); margin: 4px 0; }
</style>
